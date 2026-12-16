//! A clock that also runs where the standard library has none.
//!
//! `std::time::Instant` panics on `wasm32-unknown-unknown`, which is where
//! this crate runs in a browser. There the time is the JavaScript realm's:
//! its time origin plus `performance.now()`, which is the same moment on
//! every thread of a page, as far as their clocks agree.

use std::time::Duration;

/// The time since some moment in the past that is the same for every thread
/// of the process. It never goes back.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn now() -> Duration {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

#[cfg(all(target_arch = "wasm32", feature = "js"))]
pub(crate) fn now() -> Duration {
    use wasm_bindgen::prelude::*;

    // The thread's own clock, as it is when this module loads: an embedder may
    // give a worker's global another realm's properties while its guest runs
    // (Nauta installs its page's Window there, with that page's
    // `performance`).
    #[wasm_bindgen(inline_js = "
const wasmerGuiPerformance = globalThis.performance;
const wasmerGuiStart = Date.now();
// A realm without `performance` gets the wall clock from when this loaded.
const wasmerGuiNow = typeof wasmerGuiPerformance?.now === 'function'
  ? wasmerGuiPerformance.now.bind(wasmerGuiPerformance)
  : () => Date.now() - wasmerGuiStart;
export function wasmer_gui_clock_now() { return wasmerGuiNow(); }
// Without `timeOrigin`, where the wall clock puts it: `now` is not counted
// from when this loaded, and the sum is compared across threads.
export const wasmer_gui_clock_origin =
  wasmerGuiPerformance?.timeOrigin ?? wasmerGuiStart - wasmerGuiNow();
")]
    extern "C" {
        #[wasm_bindgen(js_name = wasmer_gui_clock_now)]
        fn performance_now() -> f64;
        // A constant of the thread's realm: read once for each.
        #[wasm_bindgen(thread_local_v2, js_name = wasmer_gui_clock_origin)]
        static TIME_ORIGIN: f64;
    }
    let milliseconds = TIME_ORIGIN.with(|origin| *origin) + performance_now();
    Duration::from_secs_f64(milliseconds.max(0.0) / 1000.0)
}

/// Without JavaScript there is no clock to read on this target. Time stands
/// still: waits end when they are woken, and never by themselves.
#[cfg(all(target_arch = "wasm32", not(feature = "js")))]
pub(crate) fn now() -> Duration {
    Duration::ZERO
}
