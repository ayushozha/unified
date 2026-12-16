//! Metal's part of [`presentation_feedback`](super): a `CAMetalLayer` that
//! says which drawable it handed out, and the drawable's presented handler.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;
use std::time::Duration;

use super::PresentationFeedback;
use crate::WindowTarget;

unsafe extern "C" {
    fn wasmer_gui_surface_feedback_layer_new() -> *mut c_void;
    fn wasmer_gui_surface_feedback_layer_take_drawable(layer: *mut c_void) -> *mut c_void;
    fn wasmer_gui_surface_drawable_on_presented(
        drawable: *mut c_void,
        callback: unsafe extern "C" fn(*mut c_void, f64),
        context: *mut c_void,
    );
    fn wasmer_gui_surface_feedback_release(object: *mut c_void);
    fn wasmer_gui_surface_host_time() -> f64;
}

impl PresentationFeedback {
    /// A new `CAMetalLayer` that remembers the drawable it last handed out,
    /// with the reference the caller now holds. A renderer presents to it,
    /// and [`PresentationFeedback::for_metal_layer`] follows its frames.
    pub fn new_metal_layer() -> NonNull<c_void> {
        // SAFETY: no arguments; the function returns a retained object.
        NonNull::new(unsafe { wasmer_gui_surface_feedback_layer_new() })
            .expect("a CAMetalLayer subclass is always made")
    }

    /// Follows the frames of `layer`, taking over the caller's reference to
    /// it. A layer that is not one of [`PresentationFeedback::new_metal_layer`]'s
    /// has no frames to follow.
    ///
    /// # Safety
    /// `layer` is a live `CALayer`, and the reference is the caller's to give.
    pub unsafe fn for_metal_layer(layer: NonNull<c_void>) -> Self {
        Self(Source(layer))
    }
}

/// Core Animation's clock (`CACurrentMediaTime`), in seconds: the one Metal
/// says when a drawable was presented on.
fn host_time() -> f64 {
    // SAFETY: no arguments.
    unsafe { wasmer_gui_surface_host_time() }
}

/// A feedback layer, and a reference to it.
pub(super) struct Source(NonNull<c_void>);

// SAFETY: a retained CAMetalLayer. Taking its last drawable is atomic, and
// an Objective-C object may be released on any thread.
unsafe impl Send for Source {}
unsafe impl Sync for Source {}

impl Source {
    /// The drawable the layer last handed out, if it has handed one out
    /// since last asked.
    pub(super) fn frame(&self) -> Option<Frame> {
        // SAFETY: a live layer: this holds a reference to it.
        NonNull::new(unsafe { wasmer_gui_surface_feedback_layer_take_drawable(self.0.as_ptr()) })
            .map(Frame)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: the reference this holds.
        unsafe { wasmer_gui_surface_feedback_release(self.0.as_ptr()) }
    }
}

/// A drawable a feedback layer handed out, held until presented.
pub(super) struct Frame(NonNull<c_void>);

// SAFETY: a retained Objective-C object; MTLDrawable's presented handlers may
// be added from any thread.
unsafe impl Send for Frame {}

impl Frame {
    pub(super) fn presenting(self, window: &Arc<dyn WindowTarget>, index: u64) {
        let window = Arc::downgrade(window);
        let presented = host_time();
        self.on_presented(move |displayed| {
            let Some(window) = window.upgrade() else {
                return;
            };
            let (presented_ago, displayed_ago) = ago(host_time(), presented, displayed);
            window.frame_presented(index, presented_ago, displayed_ago);
        });
    }

    /// Calls `report` with the time the drawable reached the display, on
    /// [`host_time`]'s clock, or 0 if it never will. Called before the
    /// drawable is presented; `report` runs on a thread of Core Animation's.
    /// Metal calls every presented handler, also for a drawable it drops; if
    /// it never does (the present failed before reaching Metal), `report` and
    /// what it holds are never freed.
    fn on_presented<F: FnOnce(f64) + Send + 'static>(self, report: F) {
        unsafe extern "C" fn call<F: FnOnce(f64)>(context: *mut c_void, presented: f64) {
            // SAFETY: the matching call::<F> below takes back the box once.
            let report = unsafe { Box::from_raw(context.cast::<F>()) };
            report(presented);
        }
        // The concrete closure has a thin pointer, so the context only
        // needs one allocation and no trait object.
        let report = Box::new(report);
        let drawable = std::mem::ManuallyDrop::new(self);
        // SAFETY: a retained drawable, whose reference the call takes over,
        // and a context `call` reclaims when the handler runs.
        unsafe {
            wasmer_gui_surface_drawable_on_presented(
                drawable.0.as_ptr(),
                call::<F>,
                Box::into_raw(report).cast(),
            )
        }
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: the reference this holds.
        unsafe { wasmer_gui_surface_feedback_release(self.0.as_ptr()) }
    }
}

/// How long before `now` a frame was presented, and displayed (`None` for
/// Metal's 0: never), all on [`host_time`]'s clock. A time still ahead of
/// `now`, or one that is no time at all, counts as `now`.
fn ago(now: f64, presented: f64, displayed: f64) -> (Duration, Option<Duration>) {
    let ago = |time: f64| Duration::try_from_secs_f64(now - time).unwrap_or_default();
    (ago(presented), (displayed > 0.0).then(|| ago(displayed)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_told_as_how_long_ago_and_a_frame_never_displayed_as_none() {
        let (presented, displayed) = ago(100.0, 99.984, 99.996);
        assert_eq!(presented, Duration::from_secs_f64(100.0 - 99.984));
        assert_eq!(displayed, Some(Duration::from_secs_f64(100.0 - 99.996)));
        // Metal reports 0 for a drawable that was never displayed.
        assert_eq!(ago(100.0, 99.984, 0.0).1, None);
        // A display time still ahead (the handler ran before the refresh)
        // and a time that is none are told as now, not as a panic.
        assert_eq!(ago(100.0, 99.984, 100.002).1, Some(Duration::ZERO));
        assert_eq!(
            ago(100.0, f64::NAN, f64::INFINITY),
            (Duration::ZERO, Some(Duration::ZERO))
        );
    }

    #[test]
    fn a_layer_with_no_drawable_handed_out_has_no_frame_to_follow() {
        let layer = PresentationFeedback::new_metal_layer();
        // SAFETY: the new layer, and the reference it came with.
        let feedback = unsafe { PresentationFeedback::for_metal_layer(layer) };
        assert!(feedback.0.frame().is_none());
    }
}
