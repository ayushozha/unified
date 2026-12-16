//! Native windows as presentation targets.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};
use winit::window::Window;

use super::{Command, Shared, WindowKey, WinitSystem};
use crate::abi::enums::event_class;
use crate::surface::{SurfaceProvider, SurfaceTarget, WindowTarget};
use crate::system::{SURFACE_SELECTOR_PREFIX, SinkWatch};

#[cfg(target_os = "macos")]
#[path = "retained_surface.rs"]
mod retained_surface;

/// How many times in a row the GPU has to find a window unseen before the
/// guest is told. A new window is unseen for a moment, which is not news.
const UNSEEN_BEFORE_TOLD: u32 = 6;

/// The renderer publishes display times on the loop's clock. The last
/// timestamp is the entire message, so no other data needs ordering and
/// the window system need not wake up to receive it.
#[derive(Default)]
pub(super) struct LastDisplay(AtomicU64);

impl LastDisplay {
    fn record(&self, displayed: u64) {
        if displayed != 0 && self.0.fetch_max(displayed, Ordering::Relaxed) == 0 {
            crate::host::log(|| "first surface display timestamp received".to_owned());
        }
    }

    pub(super) fn age(&self, now: Duration, valid_from: Duration) -> Option<Duration> {
        let stamp = self.0.load(Ordering::Relaxed);
        let display = Duration::from_nanos(stamp);
        if stamp == 0 || display < valid_from {
            return None;
        }
        now.checked_sub(display)
    }
}

/// What the loop hands out of a window for a surface.
pub(super) struct SurfaceParts {
    pub(super) window: Arc<Window>,
    pub(super) key: WindowKey,
    /// The window's size, kept current by the loop: width, then height in
    /// the upper half.
    pub(super) size: Arc<AtomicU64>,
    /// How many times the window system has said whether the window can be
    /// seen, counted by the loop.
    pub(super) seen_said: Arc<AtomicU64>,
    /// What the window's guest asks to be told.
    pub(super) watch: SinkWatch,
    pub(super) last_display: Option<Arc<LastDisplay>>,
}

/// A native window a guest's surface presents to.
struct SurfaceWindow {
    /// `None` only while being dropped.
    window: Option<Arc<Window>>,
    key: WindowKey,
    size: Arc<AtomicU64>,
    shared: Arc<Shared>,
    seen_said: Arc<AtomicU64>,
    /// `seen_said` as it was before the GPU last looked at the window.
    said_before: AtomicU64,
    /// How many times in a row the GPU has found the window unseen.
    unseen: AtomicU32,
    /// One more than the `seen_said` the loop was last told "unseen" with,
    /// so that it is told once.
    told: AtomicU64,
    watch: SinkWatch,
    last_display: Option<Arc<LastDisplay>>,
}

impl SurfaceWindow {
    fn window(&self) -> &Window {
        self.window.as_ref().expect("present until dropped")
    }
}

impl HasWindowHandle for SurfaceWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        self.window().window_handle()
    }
}

impl HasDisplayHandle for SurfaceWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.window().display_handle()
    }
}

impl WindowTarget for SurfaceWindow {
    fn size(&self) -> (u32, u32) {
        // Not asked of the window: on some platforms that is a round trip
        // to the loop's thread.
        let size = self.size.load(Ordering::Acquire);
        (size as u32, (size >> 32) as u32)
    }

    #[cfg(target_os = "macos")]
    fn retained_metal_presenter(&self) -> Option<Box<dyn crate::surface::RetainedMetalPresenter>> {
        let raw_window_handle::RawWindowHandle::AppKit(handle) =
            self.window_handle().ok()?.as_raw()
        else {
            return None;
        };
        // SAFETY: winit only returns an AppKit window handle on the main
        // thread. Window keeps the NSView alive.
        unsafe { retained_surface::CocoaPresenter::attach(handle.ns_view) }
    }

    fn run_on_owner_thread(&self, work: Box<dyn FnOnce() + Send>) {
        let (done, wait) = mpsc::channel();
        let sent = self.shared.send(Command::Run(Box::new(move || {
            work();
            let _ = done.send(());
        })));
        if sent {
            // Ends without the work having run when the loop has ended.
            let _ = wait.recv();
        }
    }

    fn wants_frame_presented(&self) -> bool {
        self.last_display.is_some() || self.watch.wants(event_class::PRESENTATION)
    }

    /// The renderer measured how long ago, so the times only need this
    /// clock's present moment taken off.
    fn frame_presented(
        &self,
        frame: u64,
        presented_ago: Duration,
        displayed_ago: Option<Duration>,
    ) {
        let now = self.shared.started.elapsed();
        // Never 0 for a displayed frame: 0 says it was not.
        let time = |ago: Duration| (now.saturating_sub(ago).as_nanos() as u64).max(1);
        let displayed = displayed_ago.map_or(0, time);
        if let Some(last) = &self.last_display {
            last.record(displayed);
            if !self.watch.wants(event_class::PRESENTATION) {
                return;
            }
        }
        self.shared.send(Command::FramePresented {
            window: self.key,
            frame,
            presented: time(presented_ago),
            displayed,
        });
    }

    fn pre_present(&self) {
        self.unseen.store(0, Ordering::Release);
        // Wayland paces a window's redraw requests by its presents. Asked of
        // the window directly there; elsewhere winit has nothing to do, and
        // on some platforms would cross to the loop's thread to do it.
        #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
        self.window().pre_present_notify();
    }

    /// The GPU is sometimes the only one to know that a window cannot be
    /// seen: a window opened behind a locked screen on macOS was never seen,
    /// so the window system has no change to announce. The guest is told
    /// through the window all the same, and stops drawing for nobody.
    ///
    /// The loop is given the count of what the window system had said before
    /// the GPU looked, and believes this only if nothing was said since: a
    /// window that has just come into view is not called unseen by a word
    /// that was on its way.
    fn wait_presentable(&self, timeout: Duration) {
        let said = self
            .said_before
            .swap(self.seen_said.load(Ordering::Acquire), Ordering::AcqRel);
        let unseen = self.unseen.fetch_add(1, Ordering::AcqRel) + 1;
        if unseen >= UNSEEN_BEFORE_TOLD && self.told.swap(said + 1, Ordering::AcqRel) != said + 1 {
            self.shared.send(Command::Unseen {
                window: self.key,
                said,
            });
        }
        std::thread::sleep(timeout);
    }
}

impl Drop for SurfaceWindow {
    /// A window is let go of on the thread that made it. A surface is
    /// dropped wherever the guest drops it, so the window is sent home; and
    /// when there is no loop left to send it to, the process is ending and
    /// the window is left as it is rather than freed from the wrong thread.
    fn drop(&mut self) {
        if let Some(window) = self.window.take()
            && let Err(window) = self.shared.send_window_home(window)
        {
            std::mem::forget(window);
        }
    }
}

struct NativeSurfaces {
    shared: Arc<Shared>,
    fallback: Option<Arc<dyn SurfaceProvider>>,
}

impl SurfaceProvider for NativeSurfaces {
    fn open(&self, selector: &str) -> Option<SurfaceTarget> {
        if !selector.starts_with(SURFACE_SELECTOR_PREFIX) {
            return self.fallback.as_ref()?.open(selector);
        }
        let (reply, answer) = mpsc::sync_channel(1);
        if !self.shared.send(Command::Surface {
            selector: selector.to_owned(),
            reply,
        }) {
            return None;
        }
        let parts = answer.recv().ok()??;
        Some(SurfaceTarget::Window(Arc::new(SurfaceWindow {
            window: Some(parts.window),
            key: parts.key,
            size: parts.size,
            shared: Arc::clone(&self.shared),
            said_before: AtomicU64::new(parts.seen_said.load(Ordering::Acquire)),
            seen_said: parts.seen_said,
            unseen: AtomicU32::new(0),
            told: AtomicU64::new(0),
            watch: parts.watch,
            last_display: parts.last_display,
        })))
    }
}

impl WinitSystem {
    /// Opens native presentation targets by selector. Selectors that name
    /// no window here go to `fallback`.
    pub fn surfaces(&self, fallback: Option<Arc<dyn SurfaceProvider>>) -> Arc<dyn SurfaceProvider> {
        Arc::new(NativeSurfaces {
            shared: Arc::clone(&self.shared),
            fallback,
        })
    }
}

#[cfg(test)]
mod feedback_tests {
    use super::*;

    #[test]
    fn dropped_late_and_pre_resize_frames_cannot_move_the_clock_back() {
        let last = LastDisplay::default();
        let ns = Duration::from_nanos;
        assert_eq!(last.age(ns(50), ns(0)), None);
        last.record(45);
        last.record(0);
        last.record(12);
        assert_eq!(last.age(ns(50), ns(0)), Some(ns(5)));
        assert_eq!(last.age(ns(44), ns(0)), None);
        assert_eq!(last.age(ns(50), ns(46)), None);
        last.record(49);
        assert_eq!(last.age(ns(50), ns(46)), Some(ns(1)));
    }
}
