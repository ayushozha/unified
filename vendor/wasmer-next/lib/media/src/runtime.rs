//! Registration of the media import module in a native Wasmer instance.

use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, MutexGuard};
use std::time::{Duration, Instant};

use wasmer::{
    AsStoreMut, AsyncEnv, ExternType, Function, FunctionEnv, FunctionEnvMut, FunctionType, Imports,
    Memory, MemoryView, Module, RuntimeError, StoreMut, Type, Value,
};

use crate::abi::{self, Import, WasmType};

/// An embedder-owned media scope. Share a handler across a command's Wasm threads.
///
/// Guest memory is available for the duration of each call. Copy any input that an
/// asynchronous backend will use before returning.
///
/// `interrupted` tells whether the system has a signal for the calling thread, or its
/// end. A call that waits asks it between short sleeps and returns early, without an
/// error, once it says so: the guest goes on after a signal.
pub trait Handler: Send + Sync + 'static {
    fn call(
        &self,
        import: &'static Import,
        args: &[Value],
        memory: Option<MemoryView<'_>>,
        interrupted: &dyn Fn() -> bool,
    ) -> Result<u32, RuntimeError>;
}

/// How long a wait sleeps before it asks again whether it is interrupted.
const WAIT_SLICE: Duration = Duration::from_millis(50);

/// Waits on `ready` while `waiting` holds, for up to `timeout` nanoseconds. Also returns
/// whether the wait was cut short because it was `interrupted`.
pub(crate) fn wait_while<'a, T>(
    ready: &Condvar,
    mut state: MutexGuard<'a, T>,
    timeout: u64,
    interrupted: &dyn Fn() -> bool,
    mut waiting: impl FnMut(&mut T) -> bool,
) -> (MutexGuard<'a, T>, bool) {
    // A timeout too long for the clock lasts for ever.
    let deadline = (timeout != abi::WAIT_FOREVER)
        .then(|| Instant::now().checked_add(Duration::from_nanos(timeout)))
        .flatten();
    while waiting(&mut state) {
        let slice = match deadline {
            Some(deadline) => deadline
                .saturating_duration_since(Instant::now())
                .min(WAIT_SLICE),
            None => WAIT_SLICE,
        };
        if slice.is_zero() {
            break;
        }
        if interrupted() {
            return (state, true);
        }
        state = ready.wait_timeout(state, slice).unwrap().0;
    }
    (state, false)
}

/// Whether the system has work for the thread that asks: a signal, or the end of its
/// process.
pub(crate) use wasmer_extension::PendingWork;

/// Finds the [`PendingWork`] of an instance's current thread. Asked on every call: an
/// instance can change threads, as it does for a `vfork`.
pub(crate) type FindPendingWork = Box<dyn Fn(&mut StoreMut<'_>) -> Arc<dyn PendingWork> + Send>;

/// The import module for embedders that disable media.
pub struct Disabled;

impl Handler for Disabled {
    fn call(
        &self,
        _import: &'static Import,
        _args: &[Value],
        _memory: Option<MemoryView<'_>>,
        _interrupted: &dyn Fn() -> bool,
    ) -> Result<u32, RuntimeError> {
        Ok(abi::status::UNIMPLEMENTED)
    }
}

struct Environment {
    handler: Arc<dyn Handler>,
    memory: Option<Memory>,
    pending_work: Option<FindPendingWork>,
    /// The runtime's own yield, which a blocking import calls on its way back when work is
    /// pending, so that the work runs (`InstanceContext::system_yield`).
    system_yield: Option<Function>,
}

/// Stores the environment for one Wasm instance's media imports.
pub struct Registration {
    environment: FunctionEnv<Environment>,
}

impl Registration {
    /// Attach an exported memory after instantiation. Supply an imported memory to
    /// [register] if a Wasm start function needs to call imports that access memory.
    pub fn bind_memory(&self, store: &mut impl AsStoreMut, memory: Memory) {
        self.environment.as_mut(store).memory = Some(memory);
    }

    pub(crate) fn set_pending_work(&self, store: &mut impl AsStoreMut, find: FindPendingWork) {
        self.environment.as_mut(store).pending_work = Some(find);
    }

    pub(crate) fn set_system_yield(&self, store: &mut impl AsStoreMut, yields: Option<Function>) {
        self.environment.as_mut(store).system_yield = yields;
    }

    /// Lets go of the store's objects.
    pub(crate) fn release(&self, store: &mut impl AsStoreMut) {
        let environment = self.environment.as_mut(store);
        environment.memory = None;
        environment.pending_work = None;
        environment.system_yield = None;
    }
}

/// Register the media functions imported by `module` in `imports`.
///
/// Unknown functions in the same ABI module get a no-op stub if their result is
/// a status or void. Known signatures are checked before modifying the imports.
pub fn register(
    store: &mut impl AsStoreMut,
    module: &Module,
    imports: &mut Imports,
    handler: Arc<dyn Handler>,
    imported_memory: Option<Memory>,
) -> Result<Option<Registration>, RuntimeError> {
    let definitions = definitions(module)?;
    if definitions.is_empty() {
        return Ok(None);
    }

    let environment = FunctionEnv::new(
        store,
        Environment {
            handler,
            memory: imported_memory,
            pending_work: None,
            system_yield: None,
        },
    );
    for (name, (signature, known)) in definitions {
        let function = match known {
            Some(item) => register_known(store, &environment, item, signature),
            None => register_stub(store, signature),
        };
        imports.define(abi::IMPORT_MODULE, &name, function);
    }
    Ok(Some(Registration { environment }))
}

/// Media imports by name: each one's signature, and what the ABI knows of it (`None`: a
/// function this version does not have).
pub(crate) type Definitions = BTreeMap<String, (FunctionType, Option<&'static Import>)>;

/// The media functions `module` imports. Fails on a known function whose signature
/// differs from the ABI's, on an unknown one with neither a status nor no result, and on
/// two imports of one name with different signatures.
pub(crate) fn definitions(module: &Module) -> Result<Definitions, RuntimeError> {
    let mut definitions = BTreeMap::new();
    for import in module.imports() {
        if import.module() != abi::IMPORT_MODULE {
            continue;
        }

        let name = import.name();
        let ExternType::Function(signature) = import.ty() else {
            return Err(RuntimeError::new(format!(
                "{name} is a non-function media import"
            )));
        };
        let known = abi::IMPORTS.iter().find(|item| item.name == name);
        let supported_signature = match known {
            Some(item) => {
                signature
                    .params()
                    .iter()
                    .copied()
                    .eq(item.params.iter().copied().map(wasm_type))
                    && signature
                        .results()
                        .iter()
                        .copied()
                        .eq(item.result.into_iter().map(wasm_type))
            }
            None => matches!(signature.results(), [] | [Type::I32]),
        };
        if !supported_signature {
            return Err(RuntimeError::new(format!(
                "unsupported signature for {name}"
            )));
        }

        if let Some((previous, _)) = definitions.insert(name.to_owned(), (signature.clone(), known))
        {
            if previous != *signature {
                return Err(RuntimeError::new(format!(
                    "conflicting signatures for {name}"
                )));
            }
        }
    }
    Ok(definitions)
}

fn wasm_type(ty: WasmType) -> Type {
    match ty {
        WasmType::I32 => Type::I32,
        WasmType::I64 => Type::I64,
        WasmType::F32 => Type::F32,
    }
}

fn register_known(
    store: &mut impl AsStoreMut,
    environment: &FunctionEnv<Environment>,
    item: &'static Import,
    signature: FunctionType,
) -> Function {
    if item.blocking {
        // A wait that pending work cut short lets the work in on its way back: a guest that
        // waits again and again, with no system call of its own, still takes its signals and
        // its end.
        return Function::new_async(
            store,
            environment,
            signature,
            async move |cx: &mut AsyncEnv<Environment>, args: &[Value]| {
                let (status, system_yield) = cx.with(|mut env| call(&mut env, item, args))?;
                if let Some(system_yield) = system_yield {
                    system_yield.call_async(cx, &[]).await?;
                }
                Ok(results(item, status))
            },
        );
    }
    Function::new_with_env(store, environment, signature, move |mut env, args| {
        let (status, _) = call(&mut env, item, args)?;
        Ok(results(item, status))
    })
}

/// Calls the handler for `item`. Also returns the runtime's yield when work is pending for the
/// calling thread once the call is over.
fn call(
    env: &mut FunctionEnvMut<'_, Environment>,
    item: &'static Import,
    args: &[Value],
) -> Result<(u32, Option<Function>), RuntimeError> {
    let find = env.data_mut().pending_work.take();
    let pending = find.as_ref().map(|find| find(&mut env.as_store_mut()));
    env.data_mut().pending_work = find;
    let interrupted = || pending.as_ref().is_some_and(|work| work.is_pending());
    let data = env.data();
    let memory = data.memory.as_ref().map(|memory| memory.view(&env));
    let status = data.handler.call(item, args, memory, &interrupted)?;
    let system_yield = data.system_yield.clone().filter(|_| interrupted());
    Ok((status, system_yield))
}

fn results(item: &Import, status: u32) -> Vec<Value> {
    if item.result.is_some() {
        vec![Value::I32(status as i32)]
    } else {
        Vec::new()
    }
}

pub(crate) fn register_stub(store: &mut impl AsStoreMut, signature: FunctionType) -> Function {
    let returns_status = !signature.results().is_empty();
    Function::new(store, signature, move |_| {
        Ok(if returns_status {
            vec![Value::I32(0)]
        } else {
            Vec::new()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use wasmer::{Instance, Store};

    #[test]
    fn a_wait_ends_when_interrupted_ready_or_out_of_time() {
        let (state, ready) = (Mutex::new(false), Condvar::new());
        let wait = |timeout, interrupted: &dyn Fn() -> bool, done: bool| {
            let guard = state.lock().unwrap();
            wait_while(&ready, guard, timeout, interrupted, |_| !done).1
        };
        // Interrupted, also after it slept.
        assert!(wait(abi::WAIT_FOREVER, &|| true, false));
        let asked = std::cell::Cell::new(0);
        let later = || asked.replace(asked.get() + 1) == 1;
        assert!(wait(abi::WAIT_FOREVER, &later, false));
        // What it waits for, and its timeout, come before an interruption.
        assert!(!wait(abi::WAIT_FOREVER, &|| true, true));
        assert!(!wait(0, &|| true, false));
        assert!(!wait(1_000_000, &|| false, false));
    }

    #[test]
    fn disabled_host_instantiates_every_import_and_future_functions() {
        let mut wat = String::from("(module\n");
        for import in abi::IMPORTS {
            let params = import
                .params
                .iter()
                .copied()
                .map(wat_type)
                .collect::<Vec<_>>();
            let results = import.result.into_iter().map(wat_type).collect::<Vec<_>>();
            wat.push_str(&format!(
                "(import \"{}\" \"{}\" (func",
                abi::IMPORT_MODULE,
                import.name
            ));
            if !params.is_empty() {
                wat.push_str(&format!(" (param {})", params.join(" ")));
            }
            if !results.is_empty() {
                wat.push_str(&format!(" (result {})", results.join(" ")));
            }
            wat.push_str("))\n");
        }
        wat.push_str("(import \"wasmer_media_v0\" \"wmediaFuture\" (func $future (param i64) (result i32)))\n");
        wat.push_str("(func (export \"future\") (result i32) i64.const 17 call $future))");
        let mut store = Store::default();
        let module = Module::new(&store, wat).unwrap();
        let mut imports = Imports::new();
        assert!(
            register(&mut store, &module, &mut imports, Arc::new(Disabled), None)
                .unwrap()
                .is_some()
        );
        let instance = Instance::new(&mut store, &module, &imports).unwrap();
        let future = instance
            .exports
            .get_typed_function::<(), i32>(&store, "future")
            .unwrap();
        assert_eq!(future.call(&mut store).unwrap(), 0);
    }

    fn wat_type(ty: WasmType) -> &'static str {
        match ty {
            WasmType::I32 => "i32",
            WasmType::I64 => "i64",
            WasmType::F32 => "f32",
        }
    }
}
