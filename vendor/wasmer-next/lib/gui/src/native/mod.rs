//! Native windows, through [winit](https://docs.rs/winit).
//!
//! A window system's event loop wants the process's main thread, and guests
//! run on threads of their own. [`GuiMainThread`] is how an embedder gives
//! the loop what it wants:
//!
//! ```ignore
//! fn main() -> anyhow::Result<()> {
//!     let (main_thread, windows) = wasmer_gui::native::GuiMainThread::new();
//!     let gui = wasmer_gui::GuiCtx::builder()
//!         .window_system(std::sync::Arc::new(windows))
//!         .build();
//!     // Everything else the program does happens in here, on another
//!     // thread, while this one serves the windows.
//!     main_thread.run(move || run_guests(gui))?;
//!     Ok(())
//! }
//! ```
//!
//! The display stays untouched until a guest asks for a window system or
//! the embedder explicitly starts the event loop.
//!
//! Guest threads never touch a winit window. What they ask of one is a
//! command for the loop's thread; what they want to know they read from what
//! the loop last reported. winit itself is used in this module only.

mod app;
#[cfg(feature = "clipboard")]
mod clipboard;
mod convert;
#[cfg(all(target_os = "macos", feature = "display-link"))]
mod display_link;
mod icon;
#[cfg(target_os = "macos")]
mod macos_wheel;
mod preferences;
#[rustfmt::skip]
mod keys;
#[cfg(feature = "pixels")]
mod pixels;
#[cfg(feature = "surface")]
mod surface;
mod title_bar;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use winit::event_loop::{EventLoop, EventLoopProxy};

use crate::abi::AbiEnum;
use crate::system::*;

#[cfg(target_os = "macos")]
fn appkit_window(
    window: &winit::window::Window,
) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use objc2_app_kit::NSView;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: winit's content view is alive while the window is, and this
    // runs on the main thread that owns it.
    let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    view.window()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What happens when the user asks to close a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseBehavior {
    /// The guest is told, and decides. Right for an embedder that has its own
    /// way of ending a guest.
    Request,
    /// Hide immediately while the guest asynchronously retires the window.
    HideAndRequest,
    /// The guest is told. If it has not read the request after this long, it
    /// is taken to be stuck and the run ends ([`GuiExit::Closed`]). A guest
    /// that did read it and chose to stay open (to ask about unsaved work)
    /// is left alone.
    RequestThenEnd(Duration),
}

/// What paces the redraws a guest asks for (`wguiWindowRequestRedraw`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RedrawPacing {
    /// The display's refreshes: a redraw comes when the window's display is
    /// about to refresh, so a guest can time its frames from it. Takes the
    /// `display-link` feature and macOS 14 or later (AppKit's display link).
    /// Elsewhere, and while a window has no display link, the timer paces it,
    /// as with [`RedrawPacing::Timer`]; the timer also answers a redraw that
    /// AppKit leaves unanswered for three refresh intervals.
    #[default]
    Display,
    /// A timer at the monitor's refresh rate, on every platform.
    Timer,
    /// Pace timer requests from recent surface display timestamps. This
    /// follows frames even without a guest presentation subscription. Falls
    /// back to the regular timer until a renderer reports a displayed frame.
    /// No redraw is requested by feedback alone.
    #[cfg(feature = "surface")]
    Presentation,
}

/// How the native window system behaves.
#[derive(Clone, Debug)]
pub struct NativeOptions {
    pub close: CloseBehavior,
    /// Whether a new window comes to the front and takes keyboard focus, as
    /// windows do. Off, it opens behind what the user is working in: for
    /// tests and tools that must not interrupt.
    pub activate: bool,
    /// What paces guest redraw requests: [`RedrawPacing::Display`] by default.
    pub redraw_pacing: RedrawPacing,
}

impl Default for NativeOptions {
    fn default() -> Self {
        Self {
            close: CloseBehavior::Request,
            activate: true,
            redraw_pacing: RedrawPacing::default(),
        }
    }
}

/// How a [`GuiMainThread::run`] ended.
#[derive(Debug)]
pub enum GuiExit<T> {
    /// The guest's thread finished with this.
    Finished(T),
    /// The user closed a window and the guest did not answer (see
    /// [`CloseBehavior::RequestThenEnd`]). The guest's thread is still
    /// running: stop it, or exit the process.
    Closed,
}

/// The loop's side of a window, for the guest's side to name it by.
type WindowKey = u64;

/// What a guest thread asks of the loop's thread.
enum Command {
    Create {
        // Only an embedder can supply this. The guest target is never a selector.
        replace: Option<String>,
        attributes: Box<WindowAttributes>,
        sink: Box<WindowSink>,
        reply: SyncSender<Result<Created, Status>>,
    },
    Change {
        window: WindowKey,
        change: WindowChange,
    },
    Destroy(WindowKey),
    Displays(SyncSender<Vec<DisplayData>>),
    /// The window a surface selector names, for a surface to present to.
    #[cfg(feature = "surface")]
    Surface {
        selector: String,
        reply: SyncSender<Option<surface::SurfaceParts>>,
    },
    /// Something that has to happen on the loop's thread.
    #[cfg(feature = "surface")]
    Run(Box<dyn FnOnce() + Send>),
    /// The GPU found nothing of a window to be seen, at a time when the
    /// window system had spoken of that `said` times.
    #[cfg(feature = "surface")]
    Unseen {
        window: WindowKey,
        said: u64,
    },
    /// A frame presented to a window's surface reached the display, or
    /// never will. Times on the loop's clock, in nanoseconds; `displayed` 0
    /// for never.
    #[cfg(feature = "surface")]
    FramePresented {
        window: WindowKey,
        frame: u64,
        presented: u64,
        displayed: u64,
    },
    /// A window nobody draws on any more, to be let go of where it was made.
    #[cfg(feature = "surface")]
    Release(Arc<winit::window::Window>),
    /// A guest drew a frame for a window: it waits in the slot.
    #[cfg(feature = "pixels")]
    Pixels {
        window: WindowKey,
        frame: FrameSlot,
    },
    /// The guest's thread is done: the loop ends.
    Exit,
}

struct Created {
    key: WindowKey,
    selector: String,
}

/// Where a window's newest frame waits for the loop to show it. Frames that
/// come faster than that replace each other: they are not queued.
#[cfg(feature = "pixels")]
type FrameSlot = Arc<Mutex<Option<PixelFrame>>>;

enum Link {
    /// Nobody has needed a window system yet.
    Waiting,
    /// Somebody does: the main thread is about to start the loop.
    Starting,
    Running(EventLoopProxy<()>),
    /// The loop has ended, or could not start, or was never needed.
    Closed,
}

#[cfg(target_os = "macos")]
type AppKitWindowHook = Box<dyn Fn(&str, &objc2_app_kit::NSWindow) + Send + Sync>;

struct Shared {
    #[cfg(target_os = "macos")]
    window_hook: std::sync::OnceLock<AppKitWindowHook>,
    options: NativeOptions,
    started: Instant,
    link: Mutex<Link>,
    /// Signalled when `link` changes.
    changed: Condvar,
    commands: Mutex<VecDeque<Command>>,
    /// The guests connected, for what concerns no window in particular.
    instances: Mutex<Vec<InstanceSink>>,
    /// Seeded and updated on the main thread; guest threads only read it.
    reduced_motion: AtomicU32,
    #[cfg(feature = "clipboard")]
    clipboard: clipboard::Clipboard,
    /// The clipboard sequence number guests were last told of.
    #[cfg(feature = "clipboard")]
    clipboard_seen: std::sync::atomic::AtomicU32,
}

impl Shared {
    /// The connected guests, with retired sinks removed. The guard lets an
    /// attach or preference update use the same pruning and synchronization.
    fn instances(&self) -> MutexGuard<'_, Vec<InstanceSink>> {
        let mut instances = lock(&self.instances);
        instances.retain(|instance| !instance.is_closed());
        instances
    }

    #[cfg(any(target_os = "macos", test))]
    fn update_reduced_motion(&self, preference: ReducedMotion) {
        let instances = self.instances();
        if self
            .reduced_motion
            .swap(preference as u32, Ordering::AcqRel)
            != preference as u32
        {
            for instance in &*instances {
                instance.reduced_motion_changed(preference);
            }
        }
    }

    fn start(&self) -> MutexGuard<'_, Link> {
        let mut link = lock(&self.link);
        if matches!(*link, Link::Waiting) {
            *link = Link::Starting;
            self.changed.notify_all();
        }
        link
    }

    /// Hands a command to the loop, starting the loop if this is the first.
    /// `false` when there is no loop any more: the command is dropped, and
    /// with it whatever was waiting for its answer.
    fn send(&self, command: Command) -> bool {
        let link = self.start();
        if matches!(*link, Link::Closed) {
            return false;
        }
        lock(&self.commands).push_back(command);
        if let Link::Running(proxy) = &*link {
            // Fails only when the loop has just ended; `close` deals with
            // what is left in the queue.
            let _ = proxy.send_event(());
        }
        true
    }

    /// Sends a window back to the loop's thread to be dropped there. Hands
    /// it back when there is no loop any more.
    #[cfg(feature = "surface")]
    fn send_window_home(
        &self,
        window: Arc<winit::window::Window>,
    ) -> Result<(), Arc<winit::window::Window>> {
        let mut link = lock(&self.link);
        match &*link {
            Link::Closed | Link::Waiting => return Err(window),
            Link::Starting | Link::Running(_) => {}
        }
        lock(&self.commands).push_back(Command::Release(window));
        if let Link::Running(proxy) = &mut *link {
            let _ = proxy.send_event(());
        }
        Ok(())
    }

    /// The loop is over: nothing more can be asked of it.
    fn close(&self) {
        *lock(&self.link) = Link::Closed;
        self.changed.notify_all();
        // Dropped outside the lock: a command's drop may answer a request.
        let left: Vec<Command> = lock(&self.commands).drain(..).collect();
        drop(left);
    }

    /// Tells every guest what the clipboard holds now, if that is news.
    #[cfg(feature = "clipboard")]
    fn announce_clipboard(&self) {
        let state = self.clipboard.state();
        let known = &self.clipboard_seen;
        if known.swap(state.sequence, std::sync::atomic::Ordering::AcqRel) == state.sequence {
            return;
        }
        let instances = self.instances().clone();
        for instance in instances {
            instance.clipboard_changed(ClipboardSelection::Clipboard, state);
        }
    }

    /// The guest's thread has finished.
    fn guest_finished(&self) {
        // Close an unused loop under the same lock as start(). Otherwise
        // the main thread can observe Starting without ever receiving Exit.
        // Waiting implies that no command has been queued.
        let mut link = lock(&self.link);
        if matches!(*link, Link::Waiting) {
            *link = Link::Closed;
            self.changed.notify_all();
            return;
        }
        drop(link);
        self.send(Command::Exit);
    }
}

/// The native window system. Give it to a
/// [`GuiCtxBuilder::window_system`](crate::GuiCtxBuilder::window_system);
/// its windows appear while its [`GuiMainThread`] runs.
#[derive(Clone)]
pub struct WinitSystem {
    shared: Arc<Shared>,
}

/// The main thread's part of the native window system.
pub struct GuiMainThread {
    shared: Arc<Shared>,
}

impl GuiMainThread {
    /// A window system, and the handle with which the main thread serves it.
    pub fn new() -> (GuiMainThread, WinitSystem) {
        Self::with_options(NativeOptions::default())
    }

    /// [`GuiMainThread::with_options`] with `options.redraw_pacing` set to
    /// [`RedrawPacing::Display`].
    #[cfg(feature = "display-link")]
    #[deprecated(note = "set `NativeOptions::redraw_pacing` and call `with_options`")]
    pub fn with_display_link(options: NativeOptions) -> (GuiMainThread, WinitSystem) {
        Self::with_options(NativeOptions {
            redraw_pacing: RedrawPacing::Display,
            ..options
        })
    }

    /// A window system that behaves as `options` say.
    pub fn with_options(options: NativeOptions) -> (GuiMainThread, WinitSystem) {
        let shared = Arc::new(Shared {
            #[cfg(target_os = "macos")]
            window_hook: std::sync::OnceLock::new(),
            options,
            started: Instant::now(),
            link: Mutex::new(Link::Waiting),
            changed: Condvar::new(),
            commands: Mutex::new(VecDeque::new()),
            instances: Mutex::new(Vec::new()),
            reduced_motion: AtomicU32::new(preferences::initial_reduced_motion() as u32),
            #[cfg(feature = "clipboard")]
            clipboard: clipboard::Clipboard::new(),
            #[cfg(feature = "clipboard")]
            clipboard_seen: std::sync::atomic::AtomicU32::new(0),
        });
        (
            GuiMainThread {
                shared: Arc::clone(&shared),
            },
            WinitSystem { shared },
        )
    }

    /// Runs `guest` on a thread of its own, and on this thread the window
    /// system's loop, from the moment a guest first needs it. Call it on the
    /// process's main thread; it returns when `guest` has.
    pub fn run<T: Send + 'static>(
        self,
        guest: impl FnOnce() -> T + Send + 'static,
    ) -> Result<GuiExit<T>> {
        let shared = self.shared;
        let guest_thread = {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("gui-guest".to_owned())
                .spawn(move || {
                    let result = guest();
                    shared.guest_finished();
                    result
                })
                .context("failed to start the guest's thread")?
        };
        let join = |thread: std::thread::JoinHandle<T>| {
            thread
                .join()
                .map(GuiExit::Finished)
                .map_err(|_| anyhow!("the guest's thread panicked"))
        };

        // Until a guest needs a window system, there is none.
        {
            let mut link = lock(&shared.link);
            loop {
                match &*link {
                    Link::Waiting => {
                        link = shared
                            .changed
                            .wait(link)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                    }
                    Link::Closed => {
                        drop(link);
                        return join(guest_thread);
                    }
                    Link::Starting | Link::Running(_) => break,
                }
            }
        }

        let event_loop = match EventLoop::<()>::with_user_event().build() {
            Ok(event_loop) => event_loop,
            Err(error) => {
                // No display, or a second loop in this process. The guest
                // goes on without windows: creating one fails.
                crate::host::log(|| format!("no window system: {error}"));
                shared.close();
                return join(guest_thread);
            }
        };
        *lock(&shared.link) = Link::Running(event_loop.create_proxy());
        let mut app = app::App::new(Arc::clone(&shared));
        let ran = event_loop.run_app(&mut app);
        let closed_by_user = app.closed_by_user();
        // The windows go here, on the thread that made them.
        drop(app);
        shared.close();
        ran.context("the window system's loop failed")?;
        if closed_by_user {
            return Ok(GuiExit::Closed);
        }
        join(guest_thread)
    }
}

/// The guest's side of a native window.
struct NativeWindow {
    shared: Arc<Shared>,
    key: WindowKey,
    selector: String,
    #[cfg(feature = "pixels")]
    frame: FrameSlot,
}

impl HostWindow for NativeWindow {
    fn apply(&self, change: WindowChange) {
        #[cfg(feature = "pixels")]
        let change = match change {
            WindowChange::Pixels(frame) => {
                // The newest frame takes the place of one the loop has not
                // shown yet, and the loop is told once that there is one.
                let mut slot = lock(&self.frame);
                let waiting = slot.is_some();
                *slot = Some(if waiting {
                    frame.replacing_an_unseen_frame()
                } else {
                    frame
                });
                drop(slot);
                if !waiting {
                    self.shared.send(Command::Pixels {
                        window: self.key,
                        frame: Arc::clone(&self.frame),
                    });
                }
                return;
            }
            change => change,
        };
        self.shared.send(Command::Change {
            window: self.key,
            change,
        });
    }

    fn surface_selector(&self) -> String {
        self.selector.clone()
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        self.shared.send(Command::Destroy(self.key));
    }
}

/// Whether winit will talk to a Wayland compositor here, as far as can be
/// told before it does: by the variables it goes by itself.
fn on_wayland() -> bool {
    cfg!(all(unix, not(target_os = "macos")))
        && ["WAYLAND_DISPLAY", "WAYLAND_SOCKET"]
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

impl WinitSystem {
    /// Start the main-thread event loop without waiting for a window. The
    /// host can overlap startup with device creation on another thread.
    pub fn prepare_event_loop(&self) {
        drop(self.shared.start());
    }

    /// Install host controls synchronously on the main thread before the
    /// initial geometry is reported, also when rebinding a window. The title
    /// is guest supplied. Do not block or call back into the window system.
    /// Register once before opening any windows.
    #[cfg(target_os = "macos")]
    pub fn set_window_hook(
        &self,
        hook: impl Fn(&str, &objc2_app_kit::NSWindow) + Send + Sync + 'static,
    ) -> Result<(), Status> {
        self.shared
            .window_hook
            .set(Box::new(hook))
            .map_err(|_| Status::Busy)
    }

    /// Give a new guest the platform window of a retiring guest. The host
    /// must first stop the old renderer from using any open surfaces. The
    /// old handle and selector expire on success. Size, placement and window
    /// style survive. Use the same title bar style and a fresh event sink.
    #[cfg(target_os = "macos")]
    pub fn rebind_window(
        &self,
        previous: &dyn HostWindow,
        attributes: WindowAttributes,
        sink: WindowSink,
    ) -> Result<Box<dyn HostWindow>, Status> {
        self.open_window(attributes, sink, Some(previous.surface_selector()))
    }

    fn open_window(
        &self,
        attributes: WindowAttributes,
        sink: WindowSink,
        replace: Option<String>,
    ) -> Result<Box<dyn HostWindow>, Status> {
        if !attributes.target.is_empty() {
            return Err(Status::NotFound);
        }
        if !attributes.top_level {
            return Err(Status::Denied);
        }
        let (reply, answer) = mpsc::sync_channel(1);
        if !self.shared.send(Command::Create {
            replace,
            attributes: Box::new(attributes),
            sink: Box::new(sink),
            reply,
        }) {
            return Err(Status::Unsupported);
        }
        // A command nobody takes is dropped, and its sender with it.
        let created = answer.recv().map_err(|_| Status::Unsupported)??;
        Ok(Box::new(NativeWindow {
            shared: Arc::clone(&self.shared),
            key: created.key,
            selector: created.selector,
            #[cfg(feature = "pixels")]
            frame: FrameSlot::default(),
        }))
    }
}

impl WindowSystem for WinitSystem {
    fn reduced_motion(&self) -> ReducedMotion {
        ReducedMotion::from_u32(self.shared.reduced_motion.load(Ordering::Acquire))
            .unwrap_or(ReducedMotion::Unknown)
    }

    fn info(&self) -> SystemInfo {
        use FeatureName::*;
        let mac = cfg!(target_os = "macos");
        let wayland = on_wayland();
        let x11 = cfg!(all(unix, not(target_os = "macos"))) && !wayland;
        let mut features = vec![
            Windows,
            TopLevelWindows,
            WindowStates,
            FullscreenBorderless,
            Displays,
            TextInput,
            Touch,
            RawInput,
            CursorShapes,
            CustomCursors,
            Theme,
            AttentionRequest,
        ];
        // What a platform cannot do is left out, not imitated.
        if !wayland {
            features.extend([WindowPosition, CursorWarp]);
        }
        if !mac {
            features.push(CursorConfine);
        }
        if !x11 {
            features.push(CursorLock);
        }
        if cfg!(feature = "clipboard") {
            features.extend([ClipboardText, ClipboardSyncRead]);
        }
        if cfg!(feature = "pixels") {
            features.push(PixelPresent);
        }
        // Title bars the guest draws (title_bar.rs): over the system's
        // controls only on macOS; without any elsewhere.
        features.extend([TitleBarCustom, DragRegions]);
        if mac {
            features.extend([TitleBarOverlay, RedrawReasons]);
        }
        // The program's icon (icon.rs): winit sets none on Wayland.
        if !wayland {
            features.push(AppIcon);
        }
        SystemInfo {
            host_kind: HostKind::Desktop,
            features,
            shortcut_modifier: if mac {
                modifiers::SUPER
            } else {
                modifiers::CONTROL
            },
            input_devices: input_devices::KEYBOARD | input_devices::MOUSE,
            theme: crate::system::Theme::Unknown,
            max_cursor_size: 0,
            platform: native_platform(),
        }
    }

    fn now(&self) -> u64 {
        self.shared.started.elapsed().as_nanos() as u64
    }

    fn displays(&self) -> Vec<DisplayData> {
        let (reply, answer) = mpsc::sync_channel(1);
        if !self.shared.send(Command::Displays(reply)) {
            return Vec::new();
        }
        answer.recv().unwrap_or_default()
    }

    fn attach(&self, instance: InstanceSink) {
        self.shared.instances().push(instance);
    }

    fn create_window(
        &self,
        attributes: WindowAttributes,
        sink: WindowSink,
    ) -> Result<Box<dyn HostWindow>, Status> {
        self.open_window(attributes, sink, None)
    }

    #[cfg(feature = "clipboard")]
    fn clipboard_state(&self, selection: ClipboardSelection) -> ClipboardState {
        match selection {
            ClipboardSelection::Clipboard => self.shared.clipboard.state(),
            ClipboardSelection::Primary => ClipboardState::default(),
        }
    }

    #[cfg(feature = "clipboard")]
    fn clipboard_read(
        &self,
        selection: ClipboardSelection,
        mime_type: &str,
    ) -> Result<Vec<u8>, Status> {
        match selection {
            ClipboardSelection::Clipboard => self.shared.clipboard.read(mime_type),
            ClipboardSelection::Primary => Err(Status::Unsupported),
        }
    }

    #[cfg(feature = "clipboard")]
    fn clipboard_request(
        &self,
        selection: ClipboardSelection,
        mime_type: &str,
        request: PendingRequest,
    ) {
        // Reads answer at once here, so there is nothing to fetch.
        request.complete(match self.clipboard_read(selection, mime_type) {
            Ok(_) => Status::Success,
            Err(status) => status,
        });
    }

    #[cfg(feature = "clipboard")]
    fn clipboard_write(
        &self,
        selection: ClipboardSelection,
        items: Vec<ClipboardData>,
        request: PendingRequest,
    ) {
        if selection != ClipboardSelection::Clipboard {
            return request.complete(Status::Unsupported);
        }
        let status = self.shared.clipboard.write(&items);
        request.complete(status);
        if status == Status::Success {
            let state = self.shared.clipboard.state();
            self.shared
                .clipboard_seen
                .store(state.sequence, std::sync::atomic::Ordering::Release);
            let instances = lock(&self.shared.instances).clone();
            for instance in instances {
                instance.clipboard_changed(selection, state);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::OutPtr;
    use crate::abi::api::InstanceApi;
    use crate::abi::events::Event;
    use crate::headless::HeadlessSystem;
    use crate::host::tests::Rig;
    use crate::{GuiLimits, GuiPolicy};

    #[test]
    fn finishing_without_a_window_cannot_start_the_loop_later() {
        let (_main, windows) = GuiMainThread::new();
        windows.shared.guest_finished();
        windows.prepare_event_loop();
        assert!(matches!(*lock(&windows.shared.link), Link::Closed));
        assert!(lock(&windows.shared.commands).is_empty());
    }

    #[test]
    fn concurrent_prepare_and_finish_never_strand_a_started_loop() {
        for _ in 0..16 {
            let (_main, windows) = GuiMainThread::new();
            let barrier = std::sync::Barrier::new(2);
            let started = std::thread::scope(|scope| {
                scope.spawn(|| {
                    barrier.wait();
                    windows.shared.guest_finished();
                });
                barrier.wait();
                windows.prepare_event_loop();
                matches!(*lock(&windows.shared.link), Link::Starting)
            });
            let commands = lock(&windows.shared.commands);
            if started {
                assert_eq!(commands.len(), 1);
                assert!(matches!(commands.front(), Some(Command::Exit)));
            } else {
                assert!(commands.is_empty());
                assert!(matches!(*lock(&windows.shared.link), Link::Closed));
            }
        }
    }

    #[test]
    fn early_start_is_optional_and_cannot_restart_a_closed_loop() {
        let (_main, windows) = GuiMainThread::new();
        let shared = &windows.shared;
        assert!(matches!(*lock(&shared.link), Link::Waiting));
        windows.prepare_event_loop();
        windows.clone().prepare_event_loop();
        assert!(matches!(*lock(&shared.link), Link::Starting));
        assert!(lock(&shared.commands).is_empty());
        shared.guest_finished();
        assert!(matches!(
            lock(&shared.commands).pop_front(),
            Some(Command::Exit)
        ));
        shared.close();
        windows.prepare_event_loop();
        assert!(matches!(*lock(&shared.link), Link::Closed));
        assert!(!shared.send(Command::Exit));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn installing_controls_does_not_open_a_display_or_replace_another_hook() {
        let (_main, windows) = GuiMainThread::new();
        assert_eq!(windows.set_window_hook(|_, _| {}), Ok(()));
        assert_eq!(
            windows.clone().set_window_hook(|_, _| {}),
            Err(Status::Busy)
        );
        assert!(matches!(*lock(&windows.shared.link), Link::Waiting));
    }

    #[test]
    fn only_macos_separates_frame_callbacks_from_window_redraws() {
        let (_main, windows) = GuiMainThread::new();
        assert_eq!(
            windows
                .info()
                .features
                .contains(&FeatureName::RedrawReasons),
            cfg!(target_os = "macos")
        );
    }

    #[test]
    fn cached_native_motion_suppresses_unrelated_accessibility_notifications() {
        let (_main, windows) = GuiMainThread::new();
        let rig = Rig::on(
            Arc::new(windows.clone()),
            HeadlessSystem::default(),
            GuiPolicy::default(),
            GuiLimits::default(),
        );
        let preference = if windows.reduced_motion() == ReducedMotion::Reduce {
            ReducedMotion::NoPreference
        } else {
            ReducedMotion::Reduce
        };
        windows.shared.update_reduced_motion(preference);
        assert!(
            matches!(rig.events().as_slice(), [(_, Event::AppReducedMotionChanged(event))]
            if event.preference == preference)
        );
        // A guest thread reads the cache, even if the actual system setting
        // differs. No AppKit access or native window is needed for the read.
        let guest_windows = windows.clone();
        assert_eq!(
            std::thread::spawn(move || guest_windows.reduced_motion())
                .join()
                .unwrap(),
            preference
        );
        assert_eq!(
            rig.call(|host, cx| host.instance_get_reduced_motion(
                cx,
                rig.instance,
                OutPtr::new(1024)
            ))
            .unwrap(),
            Status::Success
        );
        assert_eq!(rig.read_u32(1024), preference as u32);

        // Other accessibility settings post the same workspace notification.
        // Repeated callbacks carrying an unchanged motion value stay quiet.
        for _ in 0..8 {
            windows.shared.update_reduced_motion(preference);
        }
        assert!(rig.events().is_empty());
        windows.shared.update_reduced_motion(ReducedMotion::Unknown);
        assert!(
            matches!(rig.events().as_slice(), [(_, Event::AppReducedMotionChanged(event))]
            if event.preference == ReducedMotion::Unknown)
        );
        assert_eq!(windows.reduced_motion(), ReducedMotion::Unknown);
        rig.scope.close();
        assert!(windows.shared.instances().is_empty());
    }
}
