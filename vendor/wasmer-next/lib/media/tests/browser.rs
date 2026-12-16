//! `BrowserMediaExtension` on the engine's JavaScript backend, with a hook in place of the
//! page's media host. Run in Node with wasm-bindgen-test-runner (see the README).

#![cfg(all(target_arch = "wasm32", feature = "js"))]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;
use wasmer::{
    AsStoreMut, Imports, Instance, Memory, MemoryType, Module, Store, StoreMut, TypedFunction,
};
use wasmer_extension::{InstanceContext, InstanceExtension, PendingWork};
use wasmer_media::browser::BrowserMediaExtension;

/// `version` calls wmediaGetVersion; `feature` wmediaHasFeature; `unknown` a function this
/// ABI doesn't have; `wait` the blocking wmediaInstanceWaitEvents, forever.
const GUEST: &str = r#"
(module
  (import "wasmer_media_v0" "wmediaGetVersion" (func $version (result i32)))
  (import "wasmer_media_v0" "wmediaHasFeature" (func $feature (param i32) (result i32)))
  (import "wasmer_media_v0" "wmediaNotInThisAbi" (func $unknown (param i32) (result i32)))
  (import "wasmer_media_v0" "wmediaInstanceWaitEvents"
    (func $wait (param i32 i64 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "version") (result i32) (call $version))
  (func (export "feature") (result i32) (call $feature (i32.const 1)))
  (func (export "unknown") (result i32) (call $unknown (i32.const 9)))
  (func (export "wait") (result i32) (call $wait (i32.const 3) (i64.const -1) (i32.const 0))))
"#;

/// The same, with an imported memory.
const IMPORTED_MEMORY: &str = r#"
(module
  (import "env" "memory" (memory 1))
  (import "wasmer_media_v0" "wmediaGetVersion" (func $version (result i32)))
  (export "memory" (memory 0))
  (func (export "version") (result i32) (call $version)))
"#;

/// Imports wmediaGetVersion with a signature the ABI doesn't have.
const WRONG_SIGNATURE: &str = r#"
(module
  (import "wasmer_media_v0" "wmediaGetVersion" (func (param i32) (result i32)))
  (memory (export "memory") 1))
"#;

const NO_MEDIA: &str = r#"
(module
  (memory (export "memory") 1))
"#;

/// Whether the guest's thread has a signal.
static SIGNALLED: AtomicBool = AtomicBool::new(false);

struct Context;
struct Signal;

impl PendingWork for Signal {
    fn is_pending(&self) -> bool {
        SIGNALLED.load(Ordering::SeqCst)
    }
}

impl InstanceContext for Context {
    fn pending_work(&self, _store: &mut StoreMut<'_>) -> Arc<dyn PendingWork> {
        Arc::new(Signal)
    }

    fn memory_limit(&self, _store: &mut StoreMut<'_>) -> Option<u64> {
        None
    }
}

#[wasm_bindgen(inline_js = "
export function install_host(body) {
  globalThis.__wasmerMediaCreateImports = new Function('scope', 'memory', 'interrupted', body);
  globalThis.__mediaTest = { calls: 0, closed: 0 };
}
export function remove_host() {
  delete globalThis.__wasmerMediaCreateImports;
  globalThis.__mediaTest = { calls: 0, closed: 0 };
}
export function test_state(name) {
  return globalThis.__mediaTest[name];
}
export function set_answer(answer) {
  globalThis.__mediaTest.answer = answer;
}
export function call_interrupted() {
  return globalThis.__mediaTest.interrupted();
}
")]
extern "C" {
    fn install_host(body: &str);
    fn remove_host();
    fn test_state(name: &str) -> JsValue;
    fn call_interrupted() -> bool;
    fn set_answer(answer: JsValue);
}

/// A host whose wmediaGetVersion answers 42 and whose wait answers 5 if interrupted, else
/// 6. It records its arguments, how often it was called, and whether it was closed.
const HOST: &str = "
  const state = globalThis.__mediaTest;
  state.scope = scope;
  state.givenMemory = memory instanceof WebAssembly.Memory;
  state.interrupted = interrupted;
  return {
    imports: { wasmer_media_v0: {
      wmediaGetVersion: () => { state.calls++; return 42; },
      wmediaInstanceWaitEvents: (instance, timeout, reasons) => {
        state.calls++;
        state.timeout = typeof timeout === 'bigint' && timeout === -1n;
        if ('answer' in state) return state.answer;
        return interrupted() ? 5 : 6;
      },
    } },
    setMemory(memory) { state.setMemory = memory instanceof WebAssembly.Memory; },
    close() { state.closed++; },
  };
";

/// The same, without `setMemory`.
const HOST_WITHOUT_SET_MEMORY: &str = "
  return { imports: { wasmer_media_v0: { wmediaGetVersion: () => 42 } } };
";

/// Instantiates `wat` with the extension, calls its export `name` (none if empty), and
/// ends the instance. Answers the call's result, or the error.
fn run(wat: &str, name: &str) -> Result<i32, String> {
    let mut store = Store::default();
    let module = Module::new(&store, wat::parse_str(wat).unwrap()).map_err(|e| e.to_string())?;
    let extension = BrowserMediaExtension::new(7);
    let context: Arc<dyn InstanceContext> = Arc::new(Context);
    let mut imports = Imports::new();
    if module.imports().any(|import| import.module() == "env") {
        let memory = Memory::new(&mut store, MemoryType::new(1, None, false).unwrap()).unwrap();
        imports.define("env", "memory", memory);
    }
    let mut attachment = extension
        .prepare_imports(&module, &mut store.as_store_mut(), &context, &mut imports)
        .map_err(|e| e.message())?;
    let instance = Instance::new(&mut store, &module, &imports).map_err(|e| e.to_string())?;
    let memory = instance.exports.get_memory("memory").unwrap().clone();
    let mut answer = Ok(0);
    if let Some(attachment) = &mut attachment {
        if let Err(error) =
            attachment.configure(&module, &mut store.as_store_mut(), &instance, &memory)
        {
            answer = Err(error.message());
        }
    }
    if answer.is_ok() && !name.is_empty() {
        let export: TypedFunction<(), i32> = instance
            .exports
            .get_typed_function(&store, name)
            .map_err(|e| e.to_string())?;
        answer = export.call(&mut store).map_err(|e| e.message());
    }
    if let Some(mut attachment) = attachment {
        attachment.deactivate(&mut store.as_store_mut());
    }
    answer
}

#[wasm_bindgen_test]
fn the_hosts_imports_are_the_guests() {
    install_host(HOST);
    assert_eq!(run(GUEST, "version"), Ok(42));
    assert_eq!(test_state("calls").as_f64(), Some(1.0));
    assert_eq!(test_state("scope").as_f64(), Some(7.0));
    // An exported memory: given once the instance exists.
    assert_eq!(test_state("givenMemory").as_bool(), Some(false));
    assert_eq!(test_state("setMemory").as_bool(), Some(true));
    assert_eq!(test_state("closed").as_f64(), Some(1.0));
}

#[wasm_bindgen_test]
fn an_imported_memory_is_given_to_the_hook() {
    install_host(HOST);
    assert_eq!(run(IMPORTED_MEMORY, "version"), Ok(42));
    assert_eq!(test_state("givenMemory").as_bool(), Some(true));
    // A host given the memory needs no `setMemory`.
    install_host(HOST_WITHOUT_SET_MEMORY);
    assert_eq!(run(IMPORTED_MEMORY, "version"), Ok(42));
}

#[wasm_bindgen_test]
fn an_exported_memory_needs_set_memory() {
    install_host(HOST_WITHOUT_SET_MEMORY);
    let error = run(GUEST, "version").unwrap_err();
    assert!(error.contains("no `setMemory`"), "{error}");
}

#[wasm_bindgen_test]
fn a_wait_can_be_interrupted_by_the_guests_pending_work() {
    install_host(HOST);
    SIGNALLED.store(false, Ordering::SeqCst);
    assert_eq!(run(GUEST, "wait"), Ok(6));
    assert_eq!(
        test_state("timeout").as_bool(),
        Some(true),
        "i64 as a BigInt"
    );
    SIGNALLED.store(true, Ordering::SeqCst);
    assert_eq!(run(GUEST, "wait"), Ok(5));
    // Outside a blocking call, nothing is pending.
    assert!(!call_interrupted());
    SIGNALLED.store(false, Ordering::SeqCst);
}

#[wasm_bindgen_test]
fn an_import_the_host_lacks_is_a_stub() {
    install_host(HOST);
    assert_eq!(run(GUEST, "unknown"), Ok(0));
    assert_eq!(run(GUEST, "feature"), Ok(0));
    assert_eq!(test_state("calls").as_f64(), Some(0.0));
}

#[wasm_bindgen_test]
fn without_a_host_the_guest_is_told_media_is_unavailable() {
    // `Disabled` answers every call with WMEDIAStatus_Unimplemented, 0: no version, and
    // no feature.
    remove_host();
    assert_eq!(run(GUEST, "version"), Ok(0));
    assert_eq!(run(GUEST, "feature"), Ok(0));
    install_host("globalThis.__mediaTest.asked = true; return null;");
    assert_eq!(run(GUEST, "version"), Ok(0));
    assert_eq!(test_state("asked").as_bool(), Some(true));
}

#[wasm_bindgen_test]
fn a_host_that_fails_fails_the_instance() {
    install_host("throw new Error('no media worker');");
    let error = run(GUEST, "version").unwrap_err();
    assert!(error.contains("no media worker"), "{error}");
    install_host("return {};");
    let error = run(GUEST, "version").unwrap_err();
    assert!(error.contains("`imports` is not an object"), "{error}");
    install_host("return { imports: {} };");
    let error = run(GUEST, "version").unwrap_err();
    assert!(
        error.contains("`wasmer_media_v0` is not an object"),
        "{error}"
    );
}

#[wasm_bindgen_test]
fn a_host_made_for_an_instance_that_fails_is_closed() {
    install_host(
        "return { imports: { wasmer_media: {} }, close() { globalThis.__mediaTest.closed++; } };",
    );
    assert!(run(GUEST, "version").is_err());
    assert_eq!(test_state("closed").as_f64(), Some(1.0));
}

#[wasm_bindgen_test]
fn a_blocking_calls_answer_is_converted_as_webassembly_does() {
    install_host(HOST);
    let answer = |value: JsValue| {
        set_answer(value);
        run(GUEST, "wait")
    };
    assert_eq!(answer(4_294_967_301_f64.into()), Ok(5));
    assert_eq!(answer((-1).into()), Ok(-1));
    assert_eq!(answer("7".into()), Ok(7));
    assert_eq!(answer(true.into()), Ok(1));
    assert_eq!(answer(JsValue::UNDEFINED), Ok(0));
    assert_eq!(answer(f64::INFINITY.into()), Ok(0));
    let error = answer(js_sys::BigInt::from(1).into()).unwrap_err();
    assert!(
        error.contains("wmediaInstanceWaitEvents answered no number"),
        "{error}"
    );
}

#[wasm_bindgen_test]
fn a_wrong_signature_fails_before_the_host_is_asked() {
    install_host(HOST);
    let error = run(WRONG_SIGNATURE, "").unwrap_err();
    assert!(
        error.contains("unsupported signature for wmediaGetVersion"),
        "{error}"
    );
    assert!(test_state("scope").is_undefined());
}

#[wasm_bindgen_test]
fn a_module_without_media_is_left_alone() {
    install_host(HOST);
    assert_eq!(run(NO_MEDIA, ""), Ok(0));
    assert!(test_state("scope").is_undefined());
}
