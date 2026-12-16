//! The JavaScript host's own globals, as they are when the SDK loads.
//!
//! Some embedders install another realm's Window on an existing worker.
//! Capture the worker identity, messages, timers, clock and entropy source
//! before the first guest can replace them. Node installs its worker bridge
//! before importing this module.

use wasm_bindgen::prelude::*;

#[wasm_bindgen(inline_js = "
const host = globalThis;
const own = (name) => typeof host[name] === 'function' ? host[name].bind(host) : undefined;
const setTimer = own('setTimeout');
const clearTimer = own('clearTimeout');
const post = own('postMessage');
const performanceAtLoad = host.performance;
const cryptoAtLoad = host.crypto;
const kind = typeof host.Window === 'function' && host instanceof host.Window ? 0
  : typeof host.WorkerGlobalScope === 'function' && host instanceof host.WorkerGlobalScope ? 1
  : 2;
const isolated = typeof host.crossOriginIsolated === 'boolean' ? host.crossOriginIsolated : undefined;
export function wasmer_host_kind() { return kind; }
export function wasmer_host_set_timeout(callback, milliseconds) {
  return setTimer === undefined ? undefined : setTimer(callback, milliseconds);
}
export function wasmer_host_clear_timeout(handle) {
  if (clearTimer !== undefined && handle !== undefined) clearTimer(handle);
}
export function wasmer_host_post_message(message) {
  if (post === undefined) throw new Error('This JavaScript host has no postMessage');
  post(message);
}
export function wasmer_host_performance() { return performanceAtLoad; }
export function wasmer_host_crypto() { return cryptoAtLoad; }
export function wasmer_host_cross_origin_isolated() { return isolated; }
")]
extern "C" {
    #[wasm_bindgen(js_name = wasmer_host_kind)]
    fn host_kind() -> u32;
    #[wasm_bindgen(js_name = wasmer_host_set_timeout, catch)]
    fn host_set_timeout(callback: &JsValue, milliseconds: i32) -> Result<JsValue, JsValue>;
    #[wasm_bindgen(js_name = wasmer_host_clear_timeout, catch)]
    fn host_clear_timeout(handle: &JsValue) -> Result<(), JsValue>;
    #[wasm_bindgen(js_name = wasmer_host_post_message, catch)]
    fn host_post_message(message: &JsValue) -> Result<(), JsValue>;
    #[wasm_bindgen(js_name = wasmer_host_performance)]
    fn host_performance() -> JsValue;
    #[wasm_bindgen(js_name = wasmer_host_crypto)]
    fn host_crypto() -> JsValue;
    #[wasm_bindgen(js_name = wasmer_host_cross_origin_isolated)]
    fn host_cross_origin_isolated() -> JsValue;
}

/// What the global was when the SDK loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostKind {
    Window,
    Worker,
    Other,
}

pub(crate) fn kind() -> HostKind {
    match host_kind() {
        0 => HostKind::Window,
        1 => HostKind::Worker,
        _ => HostKind::Other,
    }
}

/// The host's `setTimeout(callback, milliseconds)`; `undefined` when the host
/// has none or refuses.
pub(crate) fn set_timeout(callback: &JsValue, milliseconds: i32) -> JsValue {
    host_set_timeout(callback, milliseconds).unwrap_or(JsValue::UNDEFINED)
}

/// The host's `clearTimeout(handle)`; nothing for `undefined`.
pub(crate) fn clear_timeout(handle: &JsValue) {
    let _ = host_clear_timeout(handle);
}

/// This worker's `postMessage(message)` to whoever created it.
pub(crate) fn post_message(message: &JsValue) -> Result<(), JsValue> {
    host_post_message(message)
}

// Not `dyn_into`: its `instanceof` would look the class up on the global,
// which may by then be the other realm's.
fn present<T: JsCast>(value: JsValue) -> Option<T> {
    (!value.is_undefined() && !value.is_null()).then(|| value.unchecked_into())
}

pub(crate) fn performance() -> Option<web_sys::Performance> {
    present(host_performance())
}

pub(crate) fn crypto() -> Option<web_sys::Crypto> {
    present(host_crypto())
}

pub(crate) fn cross_origin_isolated() -> Option<bool> {
    host_cross_origin_isolated().as_bool()
}
