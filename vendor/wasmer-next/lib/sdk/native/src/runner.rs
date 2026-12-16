//! What runs a command's program. [`crate::Command::spawn`] resolves the command and
//! builds its streams; a [`Runner`] compiles the program, creates its instances with the
//! sandbox's extensions, and ends them.
//!
//! Without the `wasix` feature no runner is compiled in. What the core only prepares for
//! one to read is then marked `allow(dead_code)`, item by item.

use std::{fmt, io, sync::Arc};

use futures::future::{BoxFuture, LocalBoxFuture};
use wlk_host::{ByteSink, ByteSource};

use wasmer_extension::{CommandRequests, CommandScope};

use crate::{
    Command, InstanceExtension, NetworkResult, Package, Result, command::SuppliedModule,
    terminal::TerminalOptions,
};

/// The program a command names, resolved.
#[cfg_attr(not(feature = "wasix"), allow(dead_code))]
pub(crate) enum Program {
    /// A command of an installed package.
    Command { package: Package, name: String },
    /// A file in the guest, such as a `#!` script.
    GuestPath(String),
    /// A module the caller supplies.
    Module(SuppliedModule),
}

/// The guest's ends of a command's streams.
#[cfg_attr(not(feature = "wasix"), allow(dead_code))]
pub(crate) struct Streams {
    pub(crate) stdin: Arc<dyn ByteSource>,
    pub(crate) stdout: Arc<dyn ByteSink>,
    pub(crate) stderr: Arc<dyn ByteSink>,
    /// Whether standard input is the host process's own.
    pub(crate) inherited_stdin: bool,
}

/// What a runner starts a program from.
#[cfg_attr(not(feature = "wasix"), allow(dead_code))]
pub(crate) struct Launch {
    /// The command as its caller built it: its arguments, environment and directories,
    /// and its sandbox with the sandbox's resources.
    pub(crate) command: Command,
    pub(crate) program: Program,
    /// The sandbox's packages, the program's own first.
    pub(crate) packages: Vec<Package>,
    pub(crate) streams: Streams,
    /// The terminal the SDK gives the program as its console.
    pub(crate) terminal: Option<TerminalOptions>,
    /// The sandbox's extensions, for every instance the runner creates.
    pub(crate) extensions: Vec<Arc<dyn InstanceExtension>>,
    /// What those extensions asked for the command as they were made: engines of its own,
    /// a call when it is killed, the stack of its guest threads, a compiler.
    pub(crate) requests: CommandRequests,
}

/// The host's end of a connection a runner made to a guest program's listener.
#[cfg_attr(not(feature = "wasix"), allow(dead_code))]
pub(crate) struct GuestEnd {
    pub(crate) stream: Arc<wlk_vnet::MemoryStream>,
    /// Woken when the stream's readiness changes.
    pub(crate) queue: wlk_wait::WaitQueue,
}

/// A program a runner started.
pub(crate) struct Started {
    pub(crate) running: Arc<dyn Running>,
    /// Whether the program has a console.
    pub(crate) console: bool,
    /// Completes with the program's status, once the runner released all it held for it.
    pub(crate) finished: LocalBoxFuture<'static, std::result::Result<i32, String>>,
}

/// Runs programs: compiles them, creates every instance of them, and ends them.
pub(crate) trait Runner: Send + Sync + 'static {
    /// Works out what the runner installs `package` from, and keeps it on the package
    /// (`PackageInner::prepared`) for every sandbox. A sandbox asks as a package joins it,
    /// so that it holds no package its runner cannot install.
    fn prepare(&self, package: &Package) -> Result<()>;

    /// Starts `launch.program`, giving `launch.extensions` to every instance it creates and
    /// the command what `launch.requests` asks for. On failure it has released whatever it
    /// built.
    fn start(&self, launch: Launch) -> LocalBoxFuture<'static, Result<Started>>;

    /// Tells whether a guest listens on TCP `port`: by opening and closing one connection
    /// through the sandbox's network provider, or by asking the sandbox's own network.
    /// `None` when the runner has no network to probe.
    fn probe_tcp(&self, port: u16) -> Option<BoxFuture<'static, NetworkResult<()>>>;

    /// Connects to the TCP server a guest program listens with on `port`, on any address:
    /// the listener is handed one end of a connection that is in memory, and no host port
    /// is used. Fails with [`crate::Error::ConnectionRefused`] when no program listens
    /// there, and waits while the listener's queue is full. `None` when the runner has no
    /// network of the sandbox's own to ask.
    fn connect_tcp(&self, port: u16) -> Option<BoxFuture<'static, Result<GuestEnd>>>;

    /// Lets go of what the runner holds for the sandbox itself, when the sandbox closes.
    fn close(&self) -> BoxFuture<'static, io::Result<()>>;
}

/// A runner's handles into one running program. They stay behind a trait object: their
/// `Send` proof walks the whole runner and is checked once, not by every crate that awaits
/// a process. After [`Running::release`], or once the program ended, each does nothing.
pub(crate) trait Running: Send + Sync {
    fn id(&self) -> u32;
    /// Whether the program ended, observed without waiting.
    fn exited(&self) -> bool;
    /// Sends `signal` (Linux numbering) to the program, as a `kill` from outside it.
    fn signal(&self, signal: i32) -> io::Result<()>;
    /// Sends `signal` to the foreground process group of the program's console, and
    /// returns whether some process has it pending now.
    fn signal_foreground(&self, signal: i32) -> io::Result<bool>;
    fn foreground_pending(&self, signal: i32) -> bool;
    fn hang_up_console(&self);
    fn resize_console(&self, columns: u32, rows: u32);
    /// Stops what the program does outside itself, such as its network, ahead of a kill.
    fn cancel(&self);
    /// Whether [`Running::cancel`] reached something of the program's.
    #[cfg(all(test, feature = "wasix"))]
    fn cancel_requested(&self) -> bool {
        false
    }
    /// Ends the program now, with whatever of it a signal does not reach.
    fn kill(&self);
    /// Lets go of the handles, once the program ended.
    #[cfg_attr(not(feature = "wasix"), allow(dead_code))]
    fn release(&self);
}

/// What extends a sandbox ([`crate::SandboxBuilder::extension`]): an [`InstanceExtension`],
/// which gives every instance its imports, or the extension that runs the sandbox's commands
/// (`wasix::Wasix`, with the `wasix` feature). Made with `into()`.
pub struct Extension(pub(crate) ExtensionKind);

pub(crate) enum ExtensionKind {
    Instance(Arc<dyn InstanceExtension>),
    #[cfg(feature = "wasix")]
    Wasix(crate::wasix::Wasix),
}

impl<E: InstanceExtension> From<E> for Extension {
    fn from(extension: E) -> Self {
        Self(ExtensionKind::Instance(Arc::new(extension)))
    }
}

#[cfg(feature = "wasix")]
impl From<crate::wasix::Wasix> for Extension {
    fn from(wasix: crate::wasix::Wasix) -> Self {
        Self(ExtensionKind::Wasix(wasix))
    }
}

type MakeExtension = dyn Fn(&mut CommandScope) -> Arc<dyn InstanceExtension> + Send + Sync;

/// Makes the instance extensions of each command ([`crate::SandboxBuilder::extension`]).
#[derive(Clone, Default)]
pub(crate) struct InstanceExtensions(Vec<Arc<MakeExtension>>);

impl InstanceExtensions {
    pub(crate) fn push(
        &mut self,
        make: impl Fn(&mut CommandScope) -> Arc<dyn InstanceExtension> + Send + Sync + 'static,
    ) {
        self.0.push(Arc::new(make));
    }

    /// The instance extensions of one command, in registration order, and what they asked
    /// for the command.
    pub(crate) fn make(&self) -> (Vec<Arc<dyn InstanceExtension>>, CommandRequests) {
        let mut scope = CommandScope::new();
        let extensions = self.0.iter().map(|make| make(&mut scope)).collect();
        (extensions, scope.into_requests())
    }
}

impl fmt::Debug for InstanceExtensions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("InstanceExtensions")
            .field(&self.0.len())
            .finish()
    }
}
