//! Media in a browser: guests get the page's media host (`browser/`), WebCodecs decoders
//! in a media worker and an AudioWorklet output.
//!
//! The host's imports are JavaScript functions that the embedder makes in each Worker that
//! instantiates guests, so [`BrowserMediaExtension`] asks for them there, through a hook
//! the embedder installs on the Worker's global:
//!
//! ```js
//! // Before the wasm-bindgen module that holds this crate is imported.
//! globalThis.__wasmerMediaCreateImports = (scope, memory, interrupted) => ({
//!   // `memory`: the instance's imported WebAssembly.Memory, or undefined.
//!   imports: { wasmer_media_v0: { /* wmediaGetVersion, ... */ } },
//!   // Called with the instance's memory once it is instantiated. Optional if the hook
//!   // was given the memory.
//!   setMemory(instanceMemory) {},
//!   // Optional: called when the instance ends.
//!   close() {},
//! });
//! ```
//!
//! - `browser/wasm-imports.mjs`'s `createBrowserMediaImports` makes those functions from a
//!   connection to the media worker and a getter for the memory, which `setMemory` can
//!   fill in.
//! - `scope` is the one given to [`BrowserMediaExtension::new`]: what an embedder that
//!   serves several sandboxes from one media worker tells them apart by.
//! - `interrupted()` says whether the guest's thread has a signal or is ending. The host
//!   asks it while `wmediaInstanceWaitEvents` waits, and returns early, as natively
//!   (`createBrowserMediaImports`' `interrupted` option does this).
//!
//! An import the hook doesn't answer is a stub, as natively. Where there is no hook, or it
//! answers `null`, guests get [`Disabled`](crate::runtime::Disabled)'s imports, which tell
//! them media is unavailable.
//!
//! Install the hook in every Worker that instantiates guests, the ones an embedder starts
//! for a guest's threads included: a Worker without it gives its guests `Disabled`. The
//! hook in place when this module loads in a Worker is kept, so that a guest's own scripts,
//! run there later, can't replace it. One installed only after that is looked up on the
//! global, each time, with no such protection.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasmer::js::AsJs;
use wasmer::{
    AsStoreMut, Extern, ExternType, Function, FunctionEnv, FunctionEnvMut, FunctionType, Imports,
    Instance, Memory, Module, RuntimeError, StoreMut, Type, Value,
};
use wasmer_extension::{InstanceAttachment, InstanceContext, InstanceExtension, PendingWork};

use crate::abi;
use crate::runtime::{definitions, register_stub, Definitions, Disabled};
use crate::MediaExtension;

#[wasm_bindgen(inline_js = "
const createdAtLoad = globalThis.__wasmerMediaCreateImports;
export function wasmer_media_create_imports(scope, memory, interrupted) {
  const create = createdAtLoad ?? globalThis.__wasmerMediaCreateImports;
  return typeof create === 'function' ? create(scope, memory, interrupted) : null;
}
")]
extern "C" {
    #[wasm_bindgen(catch)]
    fn wasmer_media_create_imports(
        scope: u32,
        memory: &JsValue,
        interrupted: &JsValue,
    ) -> Result<JsValue, JsValue>;
}

/// An instance's host, and whether it was given the instance's memory when it was made.
struct Host {
    value: JsValue,
    has_memory: bool,
}

thread_local! {
    /// Each instance's host, and the host functions that block, in the Worker that
    /// instantiated it: an attachment and a function's environment are `Send`, and so carry
    /// only keys.
    static HOSTS: RefCell<HashMap<u64, Host>> = RefCell::default();
    static BLOCKING: RefCell<HashMap<u64, js_sys::Function>> = RefCell::default();
    static NEXT_KEY: Cell<u64> = const { Cell::new(0) };
    /// The pending work of the guest threads in a blocking call, innermost last.
    static PENDING: RefCell<Vec<Arc<dyn PendingWork>>> = RefCell::default();
    /// What the hook is given as `interrupted`: one for the Worker.
    static INTERRUPTED: JsValue = Closure::<dyn Fn() -> bool>::new(|| {
        PENDING.with(|pending| pending.borrow().last().is_some_and(|work| work.is_pending()))
    })
    .into_js_value();
}

fn next_key() -> u64 {
    NEXT_KEY.with(|next| {
        let key = next.get();
        next.set(key.checked_add(1).expect("media host keys run out"));
        key
    })
}

/// Gives guests the media imports of the page's media host, in a wasm-bindgen module on
/// the engine's JavaScript backend.
///
/// Register it with what instantiates the guests, such as a WASIX v2 machine's builder.
/// See the [module](self) for the hook the embedder installs.
#[derive(Clone, Debug)]
pub struct BrowserMediaExtension {
    scope: u32,
}

impl BrowserMediaExtension {
    /// An extension whose guests get the host's imports for `scope`.
    pub fn new(scope: u32) -> Self {
        Self { scope }
    }
}

fn host_error(action: &str, value: JsValue) -> RuntimeError {
    let message = js_sys::Reflect::get(&value, &"message".into())
        .ok()
        .and_then(|message| message.as_string())
        .unwrap_or_else(|| format!("{value:?}"));
    RuntimeError::new(format!("media host: {action}: {message}"))
}

/// `value`'s property `name`, which must be an object.
fn object(value: &JsValue, name: &str) -> Result<JsValue, RuntimeError> {
    let property = js_sys::Reflect::get(value, &name.into())
        .map_err(|error| host_error(&format!("read `{name}`"), error))?;
    if property.is_object() {
        Ok(property)
    } else {
        Err(RuntimeError::new(format!(
            "media host: `{name}` is not an object"
        )))
    }
}

impl InstanceExtension for BrowserMediaExtension {
    fn provides_import(&self, namespace: &str, _name: &str) -> bool {
        // Any name: one the host doesn't have is given a stub.
        namespace == abi::IMPORT_MODULE
    }

    fn prepare_imports(
        &self,
        module: &Module,
        store: &mut StoreMut<'_>,
        context: &Arc<dyn InstanceContext>,
        imports: &mut Imports,
    ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
        // Checked before the host is asked: a guest built for another ABI fails as it
        // does natively.
        let definitions = definitions(module)?;
        if definitions.is_empty() {
            return Ok(None);
        }
        // An imported memory is there now; an exported one is bound in `configure`.
        let memory = module.imports().find_map(|import| {
            match (
                import.ty(),
                imports.get_export(import.module(), import.name()),
            ) {
                (ExternType::Memory(_), Some(Extern::Memory(memory))) => Some(memory),
                _ => None,
            }
        });
        let has_memory = memory.is_some();
        let memory = memory.map_or(JsValue::UNDEFINED, |memory| memory.as_jsvalue(store));
        let host = INTERRUPTED
            .with(|interrupted| wasmer_media_create_imports(self.scope, &memory, interrupted))
            .map_err(|error| host_error("create the imports", error))?;
        if host.is_null() || host.is_undefined() {
            return MediaExtension::new(Arc::new(Disabled))
                .prepare_imports(module, store, context, imports);
        }
        let blocking = bind(&host, definitions, store, context, imports).inspect_err(|_| {
            // Nothing else will: an instance that isn't made has no attachment.
            close(&host);
        })?;
        let key = next_key();
        HOSTS.with(|hosts| {
            hosts.borrow_mut().insert(
                key,
                Host {
                    value: host,
                    has_memory,
                },
            )
        });
        Ok(Some(Box::new(Attachment { key, blocking })))
    }
}

/// Defines the guest's media imports from `host`'s, and answers the keys of the blocking
/// ones.
fn bind(
    host: &JsValue,
    definitions: Definitions,
    store: &mut StoreMut<'_>,
    context: &Arc<dyn InstanceContext>,
    imports: &mut Imports,
) -> Result<Vec<u64>, RuntimeError> {
    let namespace = object(&object(host, "imports")?, abi::IMPORT_MODULE)?;
    let mut blocking = Vec::new();
    for (name, (signature, known)) in definitions {
        let function = js_sys::Reflect::get(&namespace, &name.as_str().into())
            .map_err(|error| host_error(&format!("read {name}"), error))?;
        // One the host lacks (an older host, or a newer guest) is a stub, as natively.
        let function = match function.dyn_into::<js_sys::Function>() {
            Ok(function) if known.is_some_and(|import| import.blocking) => {
                let key = next_key();
                blocking.push((key, function));
                interruptible(store, key, name.clone(), signature, Arc::clone(context))
            }
            Ok(function) => Function::from_jsvalue(store, &signature, &function)
                .map_err(|error| host_error(&name, error.into()))?,
            Err(_) => register_stub(store, signature),
        };
        imports.define(abi::IMPORT_MODULE, &name, function);
    }
    // Kept only now that nothing can fail: an instance that isn't made has no
    // attachment to let them go.
    Ok(blocking
        .into_iter()
        .map(|(key, function)| {
            BLOCKING.with(|functions| functions.borrow_mut().insert(key, function));
            key
        })
        .collect())
}

/// Calls the host's `close`, if it has one. Nothing can be told of a failure.
fn close(host: &JsValue) {
    if let Ok(close) = js_sys::Reflect::get(host, &"close".into())
        .and_then(|close| close.dyn_into::<js_sys::Function>())
    {
        let _ = close.call0(host);
    }
}

struct Blocking {
    key: u64,
    name: String,
    context: Arc<dyn InstanceContext>,
}

/// A host function that blocks, called with the calling thread's pending work in
/// [`PENDING`], where the hook's `interrupted` finds it.
fn interruptible(
    store: &mut StoreMut<'_>,
    key: u64,
    name: String,
    signature: FunctionType,
    context: Arc<dyn InstanceContext>,
) -> Function {
    let returns = signature.results().to_vec();
    let environment = FunctionEnv::new(store, Blocking { key, name, context });
    Function::new_with_env(
        store,
        &environment,
        signature,
        move |mut env: FunctionEnvMut<'_, Blocking>, args: &[Value]| {
            let key = env.data().key;
            let context = Arc::clone(&env.data().context);
            let pending = context.pending_work(&mut env.as_store_mut());
            let function = BLOCKING
                .with(|functions| functions.borrow().get(&key).cloned())
                .ok_or_else(|| RuntimeError::new("media host: the instance has ended"))?;
            let js_args = args.iter().map(to_js).collect::<js_sys::Array>();
            PENDING.with(|stack| stack.borrow_mut().push(pending));
            let answer = function.apply(&JsValue::UNDEFINED, &js_args);
            PENDING.with(|stack| stack.borrow_mut().pop());
            let name = &env.data().name;
            let answer = answer.map_err(|error| host_error(name, error))?;
            returns
                .iter()
                .map(|ty| from_js(name, *ty, &answer))
                .collect()
        },
    )
}

/// An argument as the engine's JavaScript backend passes it: i64 as a BigInt.
fn to_js(value: &Value) -> JsValue {
    match *value {
        Value::I32(value) => value.into(),
        Value::I64(value) => js_sys::BigInt::from(value).into(),
        Value::F32(value) => value.into(),
        Value::F64(value) => value.into(),
        _ => JsValue::UNDEFINED,
    }
}

/// An answer as WebAssembly converts a JavaScript function's: ToNumber, then ToInt32 for
/// an i32, and a BigInt for an i64.
fn from_js(name: &str, ty: Type, value: &JsValue) -> Result<Value, RuntimeError> {
    let number = || {
        if value.is_bigint() || value.is_symbol() {
            return Err(RuntimeError::new(format!(
                "media host: {name} answered no number"
            )));
        }
        // Unary `+`: ToNumber.
        Ok(value.unchecked_into_f64())
    };
    Ok(match ty {
        Type::I32 => Value::I32(to_int32(number()?)),
        Type::F32 => Value::F32(number()? as f32),
        Type::F64 => Value::F64(number()?),
        Type::I64 => Value::I64(
            i64::try_from(js_sys::BigInt::from(value.clone()))
                .map_err(|_| RuntimeError::new(format!("media host: {name} answered no i64")))?,
        ),
        other => {
            return Err(RuntimeError::new(format!(
                "media host: {name} has an answer of type {other:?}"
            )))
        }
    })
}

/// JavaScript's ToInt32: NaN and the infinities are 0, others wrap modulo 2^32.
fn to_int32(number: f64) -> i32 {
    if !number.is_finite() {
        return 0;
    }
    number.trunc().rem_euclid(4_294_967_296.0) as u32 as i32
}

/// Gives the host the instance's memory, and lets the host go with the instance.
struct Attachment {
    key: u64,
    blocking: Vec<u64>,
}

impl InstanceAttachment for Attachment {
    fn configure(
        &mut self,
        _module: &Module,
        store: &mut StoreMut<'_>,
        _instance: &Instance,
        memory: &Memory,
    ) -> Result<(), RuntimeError> {
        let host = HOSTS
            .with(|hosts| {
                hosts
                    .borrow()
                    .get(&self.key)
                    .map(|host| (host.value.clone(), host.has_memory))
            })
            .ok_or_else(|| {
                RuntimeError::new("media host: configured in a Worker that didn't make it")
            })?;
        let (host, has_memory) = host;
        let set_memory = js_sys::Reflect::get(&host, &"setMemory".into())
            .map_err(|error| host_error("read `setMemory`", error))?;
        let Ok(set_memory) = set_memory.dyn_into::<js_sys::Function>() else {
            return if has_memory {
                Ok(())
            } else {
                Err(RuntimeError::new(
                    "media host: the instance exports its memory, and the host has no `setMemory`",
                ))
            };
        };
        set_memory
            .call1(&host, &memory.as_jsvalue(store))
            .map_err(|error| host_error("bind the guest's memory", error))?;
        Ok(())
    }

    fn deactivate(&mut self, _store: &mut StoreMut<'_>) {
        let _ = BLOCKING.try_with(|functions| {
            let mut functions = functions.borrow_mut();
            for key in &self.blocking {
                functions.remove(key);
            }
        });
        let Ok(Some(host)) = HOSTS.try_with(|hosts| hosts.borrow_mut().remove(&self.key)) else {
            return;
        };
        close(&host.value);
    }
}
