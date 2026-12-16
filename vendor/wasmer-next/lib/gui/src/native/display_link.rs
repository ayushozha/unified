//! Main-thread-only AppKit pacing for guest redraw requests.

use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::NSView;
use objc2_foundation::{NSObject, NSObjectProtocol, NSRunLoop, NSRunLoopCommonModes};
use objc2_quartz_core::{CACurrentMediaTime, CADisplayLink, CAFrameRateRange};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::abi::events::WindowRedrawTimingEvent;
use crate::system::SinkWatch;

#[derive(Default)]
struct PendingRedraw(Cell<Option<Instant>>);

impl PendingRedraw {
    fn begin(&self, now: Instant, interval: Duration) -> bool {
        if self.0.get().is_some() {
            return false;
        }
        // Give AppKit several chances before falling back to a timer.
        self.0.set(Some(now + interval * 3));
        true
    }

    fn deadline(&self) -> Option<Instant> {
        self.0.get()
    }

    fn take(&self) -> bool {
        self.0.take().is_some()
    }
}

struct TargetState {
    sink: SinkWatch,
    requested: PendingRedraw,
    clock_start: Instant,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements. The target is used
    // only on AppKit's main thread and has no Drop implementation.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[name = "WasmerGuiDisplayLinkTarget"]
    #[ivars = TargetState]
    struct Target;

    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        // SAFETY: CADisplayLink calls the registered selector with itself.
        #[unsafe(method(displayLinkFired:))]
        fn fired(&self, link: &CADisplayLink) {
            let state = self.ivars();
            link.setPaused(true);
            if state.requested.take() {
                let before = state.clock_start.elapsed();
                let media_now = CACurrentMediaTime();
                let after = state.clock_start.elapsed();
                let callback = before + (after - before) / 2;
                // The request was answered even if AppKit supplied no usable
                // timestamp. A later window exposure has its own event.
                state.sink.display_refresh(redraw_timing(callback, media_now, link.targetTimestamp()));
            }
        }
    }
);

pub(super) struct DisplayLink {
    link: Retained<CADisplayLink>,
    target: Retained<Target>,
    rate: Cell<f32>,
}

impl DisplayLink {
    pub fn new(window: &Arc<Window>, clock_start: Instant, sink: SinkWatch) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
            return None;
        };
        // SAFETY: winit owns this NSView for as long as the window is alive.
        // Creation, callbacks and invalidation run on the GUI thread.
        let view = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
        if !view.respondsToSelector(sel!(displayLinkWithTarget:selector:)) {
            return None;
        }
        let target = Target::alloc(mtm).set_ivars(TargetState {
            sink,
            requested: PendingRedraw::default(),
            clock_start,
        });
        // SAFETY: NSObject supplies init and Target implements the selector
        // with CADisplayLink's callback signature.
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };
        let link = unsafe { view.displayLinkWithTarget_selector(&target, sel!(displayLinkFired:)) };
        link.setPaused(true);
        // SAFETY: the run loop and link are accessed on the main thread.
        // Common modes keep the callback active during native input tracking.
        unsafe { link.addToRunLoop_forMode(&NSRunLoop::mainRunLoop(), NSRunLoopCommonModes) };
        crate::host::log(|| "using the AppKit display link for redraws".to_owned());
        Some(Self {
            link,
            target,
            rate: Cell::new(0.0),
        })
    }

    pub fn request(&self, nominal_interval: Duration) {
        let rate = (1.0 / nominal_interval.as_secs_f64()).round().max(1.0) as f32;
        if self.rate.replace(rate) != rate {
            self.link.setPreferredFrameRateRange(CAFrameRateRange {
                minimum: rate,
                maximum: rate,
                preferred: rate,
            });
        }
        if self
            .target
            .ivars()
            .requested
            .begin(Instant::now(), nominal_interval)
        {
            self.link.setPaused(false);
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.target.ivars().requested.deadline()
    }

    pub fn cancel(&self) {
        if self.target.ivars().requested.take() {
            self.link.setPaused(true);
        }
    }
}

impl Drop for DisplayLink {
    fn drop(&mut self) {
        self.cancel();
        self.link.invalidate();
    }
}

// Core Animation and WGUI use different epochs. Transfer the signed
// time remaining on the display link to the native window system's clock.
fn redraw_timing(
    callback: Duration,
    media_now: f64,
    target: f64,
) -> Option<WindowRedrawTimingEvent> {
    if !target.is_finite() || target <= 0.0 {
        return None;
    }
    let delta = target - media_now;
    let offset = Duration::try_from_secs_f64(delta.abs()).ok()?;
    let target = if delta < 0.0 {
        callback.checked_sub(offset)?
    } else {
        callback.checked_add(offset)?
    };
    Some(WindowRedrawTimingEvent {
        callback_timestamp: u64::try_from(callback.as_nanos()).ok()?,
        target_timestamp: u64::try_from(target.as_nanos()).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_link_target_uses_wgui_epoch_and_keeps_lateness() {
        let callback = Duration::from_millis(20);
        let early = redraw_timing(callback, 8_000.0, 8_000.008).unwrap();
        assert_eq!(early.callback_timestamp, 20_000_000);
        assert_eq!(early.target_timestamp, 28_000_000);
        let late = redraw_timing(callback, 8_000.0, 7_999.996).unwrap();
        assert_eq!(late.target_timestamp, 16_000_000);
        assert!(redraw_timing(callback, 8_000.0, 7_999.0).is_none());
        assert!(redraw_timing(callback, 8_000.0, f64::NAN).is_none());
        assert!(redraw_timing(callback, 8_000.0, 0.0).is_none());
    }

    #[test]
    fn coalescing_does_not_postpone_the_redraw_fallback() {
        let pending = PendingRedraw::default();
        let now = Instant::now();
        let interval = Duration::from_millis(16);
        let due = now + 3 * interval;

        assert!(pending.begin(now, interval));
        assert!(!pending.begin(now + interval, interval));
        assert_eq!(pending.deadline(), Some(due));

        // A display callback, timer fallback or hide consumes this request
        // once. A late callback finds that it was already answered.
        assert!(pending.take());
        assert!(!pending.take());
        assert_eq!(pending.deadline(), None);
        assert!(pending.begin(due, interval));
        assert_eq!(pending.deadline(), Some(due + 3 * interval));
    }
}
