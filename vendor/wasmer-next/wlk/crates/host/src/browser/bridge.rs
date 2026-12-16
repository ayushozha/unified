//! Worker transport and JSPI entry points for the browser executor.

use super::{ADMISSIONS, admission::Ticket, block_on, io, scheduler};
use wasm_bindgen::prelude::*;

/// The embedding crate installs these callbacks on each worker before admitting work.
/// They should wrap the engine's prepare/receive_shared_object_message and collection.
/// Callbacks execute locally; only their structured-clone envelope is transported.
pub struct ObjectHooks {
    pub prepare: fn() -> Result<JsValue, JsValue>,
    pub receive: fn(JsValue) -> Result<(), JsValue>,
    pub collect: fn(),
    /// Release every remaining worker-local engine/JS root before TLS destruction.
    pub teardown: fn(),
}

thread_local! {
    static OBJECT_HOOKS: std::cell::RefCell<ObjectHooks> = const { std::cell::RefCell::new(ObjectHooks {
        prepare: || Ok(JsValue::UNDEFINED),
        receive: |_| Ok(()),
        collect: || {},
        teardown: || {},
    }) };
}

/// Set engine envelope hooks on the current worker, during its bootstrap.
pub fn set_object_hooks(hooks: ObjectHooks) {
    OBJECT_HOOKS.with_borrow_mut(|current| *current = hooks);
}

#[wasm_bindgen(module = "/src/browser/bridge.js")]
extern "C" {
    #[wasm_bindgen(catch, js_name = ensureWorker)]
    fn ensure_worker() -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_name = prepareWorker)]
    fn prepare_worker(id: u32, service: bool, jspi: bool, envelope: JsValue)
    -> Result<(), JsValue>;
    #[wasm_bindgen(js_name = jspiSupported)]
    pub(super) fn jspi_supported() -> bool;
    #[wasm_bindgen(catch, js_name = commitWorker)]
    fn commit_worker(id: u32) -> Result<(), JsValue>;
    #[wasm_bindgen(catch, js_name = emitEvent)]
    fn js_emit_event(value: JsValue) -> Result<(), JsValue>;
    #[wasm_bindgen(js_name = waitWord)]
    fn js_wait_word(memory: JsValue, address: usize, observed: i32);
    #[wasm_bindgen(js_name = notifyWord)]
    fn js_notify_word(memory: JsValue, address: usize, asynchronous: bool);
    #[wasm_bindgen(catch, js_name = waitWordAsync)]
    pub(super) fn js_wait_word_async(address: usize, observed: i32) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_name = cancelWordWait)]
    pub(super) fn js_cancel_word_wait(ticket: f64);
    #[wasm_bindgen(js_name = drivePromise)]
    pub(super) fn js_drive_promise(poll: JsValue) -> js_sys::Promise;
}

pub(super) fn check_worker() -> io::Result<()> {
    ensure_worker().map_err(js_error)
}

pub(super) fn dispatch(ticket: Ticket<'_>, service: bool, jspi: bool) -> io::Result<()> {
    let envelope = OBJECT_HOOKS
        .with_borrow(|hooks| (hooks.prepare)())
        .map_err(js_error)?;
    prepare_worker(ticket.id, service, jspi, envelope).map_err(js_error)?;
    ticket.accept();
    // A successful post is the ownership handoff. Before that, Ticket drops
    // the unclaimed closure exactly once on any bootstrap/import/clone error.
    commit_worker(ticket.id).map_err(js_error)?;
    ticket.commit();
    Ok(())
}

/// Forward an owned structured-clone notification to the embedder. This does not
/// complete an entry, release an admission or make the current worker idle.
/// The coordinator attaches the emitting worker's identity for completion fences.
pub fn emit_event(value: JsValue) -> Result<(), JsValue> {
    js_emit_event(value)
}

fn js_error(error: JsValue) -> io::Error {
    io::Error::other(format!("browser worker admission: {error:?}"))
}

pub(super) fn wait_word(word: &std::sync::atomic::AtomicI32, observed: i32) {
    js_wait_word(wasm_bindgen::memory(), word as *const _ as usize, observed);
}

pub(super) fn notify_word(word: &std::sync::atomic::AtomicI32, asynchronous: bool) {
    js_notify_word(
        wasm_bindgen::memory(),
        word as *const _ as usize,
        asynchronous,
    );
}

/// Trusted coordinator entry: import engine objects before acknowledging bootstrap.
#[wasm_bindgen]
pub fn browser_receive_envelope(envelope: JsValue) -> Result<(), JsValue> {
    OBJECT_HOOKS.with_borrow(|hooks| (hooks.receive)(envelope))
}

/// Trusted coordinator entry: IDs are scoped to this shared runtime, never reused.
/// A duplicate, stale, canceled or unaccepted dispatch is rejected before calling user code.
#[wasm_bindgen]
pub fn browser_run(id: u32) -> Result<(), JsValue> {
    let (start, lease) = ADMISSIONS
        .claim(id)
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    block_on(async move { start().await });
    drop(lease);
    browser_collect();
    Ok(())
}

/// Optional JSPI entry. The admission and worker-local roots remain owned until
/// the guest, every import driver and all admitted local cleanup have settled.
#[wasm_bindgen]
pub fn browser_run_jspi(id: u32) -> Result<js_sys::Promise, JsValue> {
    let (start, lease) = ADMISSIONS
        .claim(id)
        .map_err(|error| JsValue::from_str(&error.to_string()))?;
    let driven = scheduler::run_async(true, async move { start().await });
    Ok(scheduler::promise(async move {
        driven.await;
        drop(lease);
        browser_collect();
        Ok(JsValue::UNDEFINED)
    }))
}

/// Retain and drive an owned root or host callback on its current worker. Dropping
/// the returned Promise or a JsFuture waiter does not cancel the owned invocation.
/// Guest cancellation uses the existing Run/task lifecycle and drains before settlement.
pub fn future_to_promise(
    future: impl std::future::Future<Output = Result<JsValue, JsValue>> + 'static,
) -> js_sys::Promise {
    // Register the scope before the Promise's first microtask.
    scheduler::promise(scheduler::run_async(false, future))
}

/// Release expired worker-local engine roots after a direct root entry returns.
#[wasm_bindgen]
pub fn browser_collect() {
    OBJECT_HOOKS.with_borrow(|hooks| (hooks.collect)());
}

// The pinned build-std recipe exposes std's existing destructor runner. Merely
// freeing bindgen TLS storage would leak std::thread_local! values on wasm.
unsafe extern "C" {
    fn __wasixv2_thread_cleanup();
}

/// Final Rust call on this worker, after all task/local futures have completed.
/// JS must then destroy the allocated bindgen thread and terminate the worker.
#[wasm_bindgen]
pub fn browser_retire() {
    OBJECT_HOOKS.with_borrow(|hooks| (hooks.teardown)());
    // SAFETY: trusted coordinator sends retire only to an idle worker, once. No
    // Rust work or references into TLS survive this call (including envelope roots).
    unsafe { __wasixv2_thread_cleanup() };
}
