use std::fmt::{Debug, Display};

use js_sys::JsString;
#[cfg(test)]
use js_sys::Promise;

use wasm_bindgen::{JsCast, JsValue};
use web_sys::{Window, WorkerGlobalScope};

use crate::host_globals::{self, HostKind};

/// Try to extract the most appropriate error message from a [`JsValue`],
/// falling back to a generic error message.
pub(crate) fn js_error(value: JsValue) -> anyhow::Error {
    if let Some(e) = value.dyn_ref::<js_sys::Error>() {
        anyhow::Error::msg(String::from(e.message()))
    } else if let Some(obj) = value.dyn_ref::<js_sys::Object>() {
        anyhow::Error::msg(String::from(obj.to_string()))
    } else if let Some(s) = value.dyn_ref::<js_sys::JsString>() {
        anyhow::Error::msg(String::from(s))
    } else {
        anyhow::anyhow!("An unknown error occurred: {value:?}")
    }
}

/// A strongly-typed wrapper around `globalThis`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum GlobalScope {
    Window(Window),
    Worker(WorkerGlobalScope),
    Other(js_sys::Object),
}

impl GlobalScope {
    /// The global, by what it was when the SDK loaded: a worker's global can
    /// become `instanceof Window` later (see [`crate::host_globals`]).
    pub fn current() -> Self {
        let global_scope = js_sys::global();

        match host_globals::kind() {
            HostKind::Window => GlobalScope::Window(global_scope.unchecked_into()),
            HostKind::Worker => GlobalScope::Worker(global_scope.unchecked_into()),
            HostKind::Other => GlobalScope::Other(global_scope),
        }
    }

    /// Complete after `milliseconds`.
    ///
    /// Dropping the returned [`Delay`] early clears the timer and releases
    /// its callback immediately, so an abandoned delay never keeps a Rust
    /// closure rooted in JS until the timer would have fired.
    pub fn delay(&self, milliseconds: i32) -> Delay {
        Delay::new(milliseconds)
    }

    /// A promise that resolves after `milliseconds`.
    #[cfg(test)]
    pub fn sleep(&self, milliseconds: i32) -> Promise {
        Promise::new(&mut |resolve, reject| match self {
            GlobalScope::Window(window) => {
                let _ = window
                    .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, milliseconds);
            }
            GlobalScope::Worker(worker_global_scope) => {
                let _ = worker_global_scope
                    .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, milliseconds);
            }
            GlobalScope::Other(global) => {
                match js_sys::Reflect::get(global, &JsValue::from_str("setTimeout"))
                    .ok()
                    .and_then(|value| value.dyn_into::<js_sys::Function>().ok())
                {
                    Some(set_timeout) => {
                        let _ = set_timeout.call2(global, &resolve, &milliseconds.into());
                    }
                    None => {
                        let error = js_sys::Error::new("Unable to call setTimeout()");
                        reject.call1(&reject, &error).unwrap();
                    }
                }
            }
        })
    }

    pub fn cross_origin_isolated(&self) -> Option<bool> {
        host_globals::cross_origin_isolated()
    }
}

/// A wrapper around [`anyhow::Error`] that can be returned to JS to raise
/// an exception.
#[derive(Debug)]
pub enum Error {
    Rust(anyhow::Error),
    JavaScript(JsValue),
}

impl Error {
    pub(crate) fn js(error: impl Into<JsValue>) -> Self {
        Error::JavaScript(error.into())
    }

    pub(crate) fn into_anyhow(self) -> anyhow::Error {
        match self {
            Error::Rust(e) => e,
            Error::JavaScript(js) => js_error(js),
        }
    }
}

impl<E: Into<anyhow::Error>> From<E> for Error {
    fn from(value: E) -> Self {
        Error::Rust(value.into())
    }
}

impl From<Error> for JsValue {
    fn from(error: Error) -> Self {
        match error {
            Error::JavaScript(e) => e,
            Error::Rust(error) => {
                let message = format!("{error:#}");
                let js_error = js_sys::Error::new(&message);

                let _ = js_sys::Reflect::set(
                    &js_error,
                    &JsString::from("message"),
                    &JsString::from(message),
                );

                let _ = js_sys::Reflect::set(
                    &js_error,
                    &JsString::from("detailedMessage"),
                    &JsString::from(format!("{error:?}")),
                );

                let causes: js_sys::Array = std::iter::successors(error.source(), |e| e.source())
                    .map(|e| JsString::from(e.to_string()))
                    .collect();
                let _ = js_sys::Reflect::set(&js_error, &JsString::from("causes"), &causes);

                js_error.into()
            }
        }
    }
}

impl Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Rust(e) => Display::fmt(e, f),
            Error::JavaScript(js) => {
                if let Some(e) = js.dyn_ref::<js_sys::Error>() {
                    write!(f, "{}", String::from(e.message()))
                } else if let Some(obj) = js.dyn_ref::<js_sys::Object>() {
                    write!(f, "{}", String::from(obj.to_string()))
                } else if let Some(s) = js.dyn_ref::<js_sys::JsString>() {
                    write!(f, "{}", String::from(s))
                } else {
                    write!(f, "A JavaScript error occurred")
                }
            }
        }
    }
}

pub(crate) fn hidden<T>(_value: T, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.write_str("_")
}

/// Get a reference to the currently running module.
pub(crate) fn current_module() -> js_sys::WebAssembly::Module {
    // FIXME: Switch this to something stable and portable
    //
    // We use an undocumented API to get a reference to the
    // WebAssembly module that is being executed right now so start
    // a new thread by transferring the WebAssembly linear memory and
    // module to a worker and beginning execution.
    //
    // This can only be used in the browser. Trying to build
    // wasmer-wasix for NodeJS will probably result in the following:
    //
    // Error: executing `wasm-bindgen` over the wasm file
    //   Caused by:
    //   0: failed to generate bindings for import of `__wbindgen_placeholder__::__wbindgen_module`
    //   1: `wasm_bindgen::module` is currently only supported with `--target no-modules` and `--tar get web`
    wasm_bindgen::module().dyn_into().unwrap()
}

/// A cancellable timer future; see [`GlobalScope::delay`].
pub(crate) struct Delay {
    receiver: tokio::sync::oneshot::Receiver<()>,
    handle: JsValue,
    _callback: wasm_bindgen::closure::Closure<dyn FnMut()>,
}

impl Delay {
    fn new(milliseconds: i32) -> Self {
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let mut sender = Some(sender);
        let callback = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || {
            if let Some(sender) = sender.take() {
                let _ = sender.send(());
            }
        });
        // The host's timer, not the global's (see `crate::host_globals`).
        let handle = host_globals::set_timeout(callback.as_ref(), milliseconds);
        Delay {
            receiver,
            handle,
            _callback: callback,
        }
    }
}

impl std::future::Future for Delay {
    type Output = ();

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        std::pin::Pin::new(&mut self.receiver).poll(cx).map(|_| ())
    }
}

impl Drop for Delay {
    fn drop(&mut self) {
        // Clear first: the callback is freed right after this, and JS must
        // never call it afterwards.
        host_globals::clear_timeout(&self.handle);
    }
}
