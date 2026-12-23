use crate::network_api::{DynNetworkProvider, NetworkError};
#[cfg(feature = "wasix")]
use crate::wasix::{Wasix, WasixRunner, machine::MachineConfig};
use crate::{
    Command, CommandScope, CommandSelector, Error, FileSystem, InstanceExtension, MountMode,
    Package, PackageLoadOptions, PackageLoadProgress, PackageSource, Result, SandboxFileSystem,
    Wasmer, process::ProcessControl,
};
use crate::{
    NetworkRules,
    command::SuppliedModule,
    provider_runtime::ProviderRuntime,
    runner::{Extension, ExtensionKind, InstanceExtensions, Runner},
};
use bytes::Bytes;
use std::{
    collections::BTreeMap,
    future::{Future, IntoFuture},
    net::SocketAddr,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{
        Arc, Mutex, RwLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

/// The transport of a published port ([`SandboxBuilder::publish`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PortProtocol {
    Tcp,
    Udp,
}

/// Where the guest's listeners show up on the host with [`crate::net::Network::host`]
/// ([`SandboxBuilder::auto_publish`]), each at its own port: a TCP listener once it listens,
/// a UDP socket once the program binds it.
///
/// While on, a host port that cannot be taken fails the guest's `listen` (UDP: `bind`) as it
/// would fail a program on the host, if the program chose the port. A port the kernel picked
/// for it is published if the host has it free. A port that [`SandboxBuilder::publish`]
/// forwards is left to that.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AutoPublish {
    /// Guest listeners stay private unless published.
    #[default]
    Off,
    /// Every guest listener, on the host's loopback.
    Loopback,
    /// Where the guest bound it, as if the program ran on the host: one on the guest's
    /// loopback on the host's loopback, one on the wildcard (or the guest's own address) on
    /// the host's wildcard.
    SameAddress,
}

/// What a sandbox holds for its runner besides its packages, files and network: host
/// directories, extra commands, network rules and published ports. Unchecked.
#[derive(Clone, Debug)]
pub(crate) struct Resources {
    pub(crate) host_mounts: Vec<(PathBuf, PathBuf, MountMode)>,
    pub(crate) workspace: bool,
    pub(crate) commands: Vec<(String, Bytes)>,
    pub(crate) rules: Option<Arc<dyn NetworkRules>>,
    pub(crate) publications: Vec<(SocketAddr, u16, PortProtocol)>,
    pub(crate) auto_publish: AutoPublish,
}

impl Default for Resources {
    fn default() -> Self {
        Self {
            host_mounts: Vec::new(),
            workspace: true,
            commands: Vec::new(),
            rules: None,
            publications: Vec::new(),
            auto_publish: AutoPublish::Off,
        }
    }
}

/// Builds a process-free sandbox.
#[derive(Debug)]
pub struct SandboxBuilder {
    client: Wasmer,
    packages: Vec<PackageSource>,
    package_load_options: PackageLoadOptions,
    files: Vec<(PathBuf, Vec<u8>)>,
    env: BTreeMap<String, String>,
    mounts: Vec<MountSpec>,
    workspace_provider: Option<Arc<dyn FileSystem>>,
    network: crate::net::Network,
    resources: Resources,
    /// The sandbox's runner, when one was given.
    #[cfg(feature = "wasix")]
    wasix: Option<Wasix>,
    extensions: InstanceExtensions,
}

/// A value that can be mounted into a sandbox as an external filesystem.
///
/// Implemented for every [`FileSystem`] provider (including [`Directory`]) and
/// for `Arc<dyn FileSystem>`, so shared providers mount without manual
/// coercion.
///
/// [`Directory`]: crate::Directory
pub trait IntoFileSystem {
    fn into_filesystem(self) -> Arc<dyn FileSystem>;
}

impl IntoFileSystem for Arc<dyn FileSystem> {
    fn into_filesystem(self) -> Arc<dyn FileSystem> {
        self
    }
}

impl<T: FileSystem> IntoFileSystem for T {
    fn into_filesystem(self) -> Arc<dyn FileSystem> {
        Arc::new(self)
    }
}

impl SandboxBuilder {
    pub(crate) fn new(client: Wasmer) -> Self {
        Self {
            client,
            packages: Vec::new(),
            package_load_options: PackageLoadOptions::default(),
            files: Vec::new(),
            env: BTreeMap::new(),
            mounts: Vec::new(),
            workspace_provider: None,
            network: NetworkPolicy::Disabled.into(),
            resources: Resources::default(),
            #[cfg(feature = "wasix")]
            wasix: None,
            extensions: InstanceExtensions::default(),
        }
    }

    /// Mount the host directory `host` at the absolute guest path `guest` in every
    /// command's machine, over the packages' volumes. At `/`, the directory becomes a
    /// root layer above the packages' files. Later mounts at one path cover earlier
    /// ones.
    #[cfg(feature = "sys")]
    #[must_use]
    pub fn mount_host_dir(
        mut self,
        guest: impl Into<PathBuf>,
        host: impl Into<PathBuf>,
        mode: MountMode,
    ) -> Self {
        self.resources
            .host_mounts
            .push((guest.into(), host.into(), mode));
        self
    }

    /// Whether `/workspace` holds the sandbox's storage ([`Self::storage`]); on by
    /// default. Without it, commands start in `/` unless told otherwise, and seeded
    /// files ([`Self::file`]) are refused.
    #[must_use]
    pub fn workspace(mut self, enabled: bool) -> Self {
        self.resources.workspace = enabled;
        self
    }

    /// Install `wasm` as the command `name` (in `/bin` and `/usr/bin`) ahead of every
    /// package's commands, so it wins over a package command of the same name.
    #[must_use]
    pub fn override_command(mut self, name: impl Into<String>, wasm: impl Into<Bytes>) -> Self {
        self.resources.commands.push((name.into(), wasm.into()));
        self
    }

    /// Admit only the guest traffic `rules` allows, on top of the network policy.
    #[must_use]
    pub fn network_rules(mut self, rules: Arc<dyn NetworkRules>) -> Self {
        self.resources.rules = Some(rules);
        self
    }

    /// Forward connections to `host` (TCP), or datagrams to it (UDP), to the guest port
    /// `guest_port`. The host address is bound when the sandbox is created and released
    /// when it closes, so an address that is taken fails the creation; a connection that
    /// arrives while no command listens on the guest port is reset. Needs
    /// [`crate::net::Network::host`], whose guest listeners are otherwise private.
    #[must_use]
    pub fn publish(mut self, host: SocketAddr, guest_port: u16, protocol: PortProtocol) -> Self {
        self.resources
            .publications
            .push((host, guest_port, protocol));
        self
    }

    /// Publish the guest's listeners on the host as they listen ([`AutoPublish`]; off by
    /// default). Needs [`crate::net::Network::host`].
    #[must_use]
    pub fn auto_publish(mut self, auto_publish: AutoPublish) -> Self {
        self.resources.auto_publish = auto_publish;
        self
    }

    /// Give the sandbox an extension.
    ///
    /// An [`InstanceExtension`] gives guests its imports, on every instance the sandbox's
    /// commands create: a process's main module, its threads, the images it `execve`s and
    /// the side modules it loads. The sandbox's commands share it.
    ///
    /// WASIX (`wasix::Wasix`, with the `wasix` feature) runs the sandbox's commands, in
    /// place of the one given before it. A sandbox that is given none uses the default
    /// `Wasix`.
    #[must_use]
    pub fn extension(mut self, extension: impl Into<Extension>) -> Self {
        match extension.into().0 {
            ExtensionKind::Instance(extension) => self.extensions.push(move |_| extension.clone()),
            #[cfg(feature = "wasix")]
            ExtensionKind::Wasix(wasix) => self.wasix = Some(wasix),
        }
        self
    }

    /// [`Self::extension`] with an extension of its own for each command, from `make`: it
    /// owns what the command opens, and ends with it.
    ///
    /// `make` gets the command's [`CommandScope`], where an extension asks the sandbox's
    /// runner for what goes beyond one instance: engines of the command's own, a call when
    /// the command is killed, the stack of its guest threads, and a compiler.
    #[must_use]
    pub fn extension_per_command<E: InstanceExtension>(
        mut self,
        make: impl Fn(&mut CommandScope) -> E + Send + Sync + 'static,
    ) -> Self {
        self.extensions.push(move |scope| Arc::new(make(scope)));
        self
    }

    /// Add a package that will be resolved before sandbox creation completes.
    #[must_use]
    pub fn package(mut self, source: impl Into<PackageSource>) -> Self {
        self.packages.push(source.into());
        self
    }

    /// Observe package acquisition performed before sandbox creation.
    #[must_use]
    pub fn on_package_progress(
        mut self,
        observer: impl Fn(PackageLoadProgress) + Send + Sync + 'static,
    ) -> Self {
        self.package_load_options = self.package_load_options.on_progress(observer);
        self
    }

    /// Seed a file. Relative paths resolve beneath `/workspace`.
    #[must_use]
    pub fn file(mut self, path: impl Into<PathBuf>, bytes: impl Into<Vec<u8>>) -> Self {
        self.files.push((path.into(), bytes.into()));
        self
    }

    /// Set one sandbox-wide environment value.
    ///
    /// Sandbox values apply to every command; per-command values override
    /// them. Environment variables are visible to all code in the sandbox.
    #[must_use]
    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(key.into(), value.into());
        self
    }

    /// Set several sandbox-wide environment values.
    #[must_use]
    pub fn envs<I, K, V>(mut self, values: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.env.extend(
            values
                .into_iter()
                .map(|(key, value)| (key.into(), value.into())),
        );
        self
    }

    /// Mount an external filesystem provider at an absolute guest path.
    #[must_use]
    pub fn mount(
        mut self,
        guest_path: impl Into<PathBuf>,
        filesystem: impl IntoFileSystem,
        mode: MountMode,
    ) -> Self {
        self.mounts.push(MountSpec {
            guest_path: guest_path.into(),
            filesystem: filesystem.into_filesystem(),
            mode,
        });
        self
    }

    /// Select the storage provider for `/workspace` and the sandbox filesystem API.
    /// The default is an in-memory filesystem shared by all sandbox processes.
    #[must_use]
    pub fn storage(mut self, filesystem: impl IntoFileSystem) -> Self {
        self.workspace_provider = Some(filesystem.into_filesystem());
        self
    }

    /// Configure guest networking.
    ///
    /// Networking is disabled by default. A [`crate::net::Network`] is an exit with layers
    /// around it, as in `Network::host().policy(...)`. The sandbox's network is built from
    /// it when the sandbox is created, and the sandbox's commands share it.
    ///
    /// A [`NetworkPolicy`] is a network with no layers, kept for existing code: prefer the
    /// functions of [`crate::net::Network`]. [`NetworkPolicy::Host`] and
    /// [`NetworkPolicy::Native`] are both [`crate::net::Network::host`], an unrestricted
    /// capability grant whose guest listeners stay private unless published.
    #[must_use]
    pub fn network(mut self, network: impl Into<crate::net::Network>) -> Self {
        self.network = network.into();
        self
    }

    /// Install a target-specific virtual network provider:
    /// `network(Network::provider(provider))`.
    ///
    /// Most applications should use [`SandboxBuilder::network`]. This escape
    /// hatch is intended for SDK facades and embedders that bridge sockets to
    /// a platform facility, such as a browser service worker.
    ///
    /// The provider is asked for every bind and connection of the sandbox's
    /// programs, loopback included, so it decides what `localhost` reaches. The
    /// sandbox's commands share one port space on top of that: a port one of
    /// them holds is taken for the others.
    #[must_use]
    pub fn network_provider(mut self, provider: DynNetworkProvider) -> Self {
        self.network = crate::net::Network::provider(provider);
        self
    }

    /// Resolve packages and create the sandbox.
    ///
    /// # Errors
    ///
    /// Returns an error if the client is closed, a package cannot be loaded, or
    /// a seeded workspace file cannot be written.
    #[deprecated(note = "await the sandbox builder directly")]
    pub async fn start(self) -> Result<Sandbox> {
        self.create().await
    }

    async fn create(self) -> Result<Sandbox> {
        self.client.ensure_open()?;
        let crate::net::Network { exit, layers } = self.network;
        // A client on its embedder's runtime asks the runtime for a host network, when
        // the sandbox's network is made.
        #[cfg(all(feature = "sys", not(unix)))]
        if matches!(exit, crate::net::Exit::Host) {
            return Err(Error::CapabilityUnavailable {
                capability: "the kernel's host network needs a native client on Unix",
            });
        }
        let workspace_mounted = self.resources.workspace;
        #[cfg(feature = "wasix")]
        let machine = MachineConfig::new(
            self.resources,
            &exit,
            &layers,
            self.wasix.unwrap_or_default(),
        )?;
        if !workspace_mounted && !self.files.is_empty() {
            return Err(Error::InvalidArgument {
                message: "seeded files go in `/workspace`, which this sandbox turns off".into(),
            });
        }
        let _admission = self.client.inner.services.admit()?;

        let mut packages = Vec::with_capacity(self.packages.len());
        for package in self
            .client
            .packages()
            .load_many_with_options(self.packages, self.package_load_options)
            .await?
        {
            if !packages
                .iter()
                .any(|installed: &Package| installed.same_as(&package))
            {
                packages.push(package);
            }
        }

        let provider_runtime = ProviderRuntime::new(self.client.inner.services.clone());
        let workspace = self
            .workspace_provider
            .unwrap_or_else(|| Arc::new(crate::Directory::new()));
        let fs = SandboxFileSystem::new(workspace.clone(), provider_runtime.clone());
        for (path, bytes) in self.files {
            fs.write(path, bytes).await?;
        }
        let mut mounts = Vec::with_capacity(self.mounts.len());
        for mount in self.mounts {
            validate_mount_path(&mount.guest_path, workspace_mounted)?;
            if mounts
                .iter()
                .any(|existing: &MountSpec| existing.guest_path == mount.guest_path)
            {
                return Err(Error::InvalidGuestPath {
                    path: mount.guest_path,
                    message: "a filesystem is already mounted at this path".to_owned(),
                });
            }
            mounts.push(mount);
        }

        let provider = match exit {
            crate::net::Exit::Provider(provider) => Some(provider),
            // The kernel's own network, with no provider.
            crate::net::Exit::Disabled
            | crate::net::Exit::Host
            | crate::net::Exit::Offline
            | crate::net::Exit::Namespace(_) => None,
        };
        // The sandbox's network is made here, and its published ports are bound.
        #[cfg(feature = "wasix")]
        let runner: Option<Arc<dyn Runner>> = Some(WasixRunner::new(
            machine,
            provider,
            self.client.inner.services.clone(),
            &*self.client.inner.runtime,
        )?);
        // Nothing runs a program here: the sandbox still holds packages and files.
        #[cfg(not(feature = "wasix"))]
        let runner: Option<Arc<dyn Runner>> = {
            let _ = (provider, layers);
            None
        };
        if let Some(runner) = &runner {
            for package in &packages {
                runner.prepare(package)?;
            }
        }
        let client = self.client.clone();
        let sandbox = Sandbox {
            inner: Arc::new(SandboxInner {
                client: self.client,
                packages: RwLock::new(packages),
                workspace,
                provider_runtime,
                fs,
                env: self.env,
                mounts,
                runner,
                extensions: self.extensions,
                lifecycle: Mutex::default(),
                changed: tokio::sync::Notify::new(),
                closed: AtomicBool::new(false),
                close_started: AtomicBool::new(false),
                close_result: tokio::sync::watch::channel(None).0,
            }),
        };
        {
            let mut registered =
                client
                    .inner
                    .sandboxes
                    .lock()
                    .map_err(|_| Error::InternalState {
                        message: "the sandbox registry lock is poisoned".into(),
                    })?;
            client.ensure_open()?;
            registered.retain(|entry| entry.strong_count() != 0);
            registered.push(Arc::downgrade(&sandbox.inner));
        }
        Ok(sandbox)
    }
}

impl IntoFuture for SandboxBuilder {
    type Output = Result<Sandbox>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.create())
    }
}

/// A persistent package composition and workspace from which commands run.
#[derive(Clone)]
pub struct Sandbox {
    pub(crate) inner: Arc<SandboxInner>,
}

#[cfg_attr(not(feature = "sys"), allow(dead_code))]
pub(crate) struct SandboxInner {
    pub(crate) client: Wasmer,
    pub(crate) packages: RwLock<Vec<Package>>,
    #[cfg_attr(not(feature = "wasix"), allow(dead_code))]
    pub(crate) workspace: Arc<dyn FileSystem>,
    pub(crate) fs: SandboxFileSystem,
    #[cfg_attr(not(feature = "wasix"), allow(dead_code))]
    pub(crate) env: BTreeMap<String, String>,
    #[cfg_attr(not(feature = "wasix"), allow(dead_code))]
    pub(crate) mounts: Vec<MountSpec>,
    /// What runs the sandbox's commands, with what it holds for the sandbox: its checked
    /// options and its network. `None` leaves the sandbox unable to run programs.
    pub(crate) runner: Option<Arc<dyn Runner>>,
    /// The extensions the runner gives the instances of the sandbox's commands.
    pub(crate) extensions: InstanceExtensions,
    pub(crate) provider_runtime: ProviderRuntime,
    lifecycle: Mutex<Lifecycle>,
    changed: tokio::sync::Notify,
    close_started: AtomicBool,
    close_result: tokio::sync::watch::Sender<Option<std::result::Result<(), String>>>,
    closed: AtomicBool,
}

/// Guest network authority for a sandbox: networks with no layers, from before
/// [`crate::net::Network`], whose functions say the same and take layers. Each converts
/// into a network, so [`SandboxBuilder::network`] takes either.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NetworkPolicy {
    /// Guest socket operations fail; no external network is reachable.
    #[default]
    Disabled,
    /// The same as [`NetworkPolicy::Native`]. It was once a bridge that published every
    /// guest listener on the host on its own port; turn on
    /// [`SandboxBuilder::auto_publish`] for that.
    Host,
    /// [`crate::net::Network::host`]: the kernel's own host network, as `wasmer run` uses
    /// (native clients on Unix). Guest sockets reach the host's network directly, and
    /// guest listeners stay private unless published ([`SandboxBuilder::publish`],
    /// [`SandboxBuilder::auto_publish`]).
    Native,
}

#[derive(Clone, Debug)]
#[cfg_attr(not(all(feature = "sys", feature = "wasix")), allow(dead_code))]
pub(crate) struct MountSpec {
    pub(crate) guest_path: PathBuf,
    pub(crate) filesystem: Arc<dyn FileSystem>,
    pub(crate) mode: MountMode,
}

impl std::fmt::Debug for Sandbox {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Sandbox")
            .field("closed", &self.inner.closed.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

fn validate_mount_path(path: &Path, workspace: bool) -> Result<()> {
    // Guest paths are rooted Unix paths. `is_absolute()` is always false for
    // wasm32-unknown-unknown in current Rust std, even for `/native`.
    if !path.has_root() {
        return Err(Error::InvalidGuestPath {
            path: path.to_owned(),
            message: "mount paths must be absolute".to_owned(),
        });
    }
    super::fs::validate_guest_path(path)?;
    if path == Path::new("/") || (workspace && path == Path::new("/workspace")) {
        return Err(Error::InvalidGuestPath {
            path: path.to_owned(),
            message: "the root, and `/workspace` unless turned off, are reserved mount points"
                .to_owned(),
        });
    }
    Ok(())
}

impl Sandbox {
    /// Construct a command. Resolution occurs when it is executed. A name starting with
    /// `/` runs that guest file, as `execvp` does: a WebAssembly module, or a `#!` script
    /// whose interpreter the guest's filesystem holds.
    #[must_use]
    pub fn command(&self, selector: impl Into<CommandSelector>) -> Command {
        Command::new(self.clone(), selector.into())
    }

    /// A command that runs `module`, already compiled for `engine` (such as a `wasmer
    /// compile` artifact), as `name` (its argv[0]), on a machine with the sandbox's
    /// packages installed.
    #[must_use]
    pub fn command_module(
        &self,
        name: impl Into<String>,
        engine: wasmer::Engine,
        module: wasmer::Module,
    ) -> Command {
        Command::module(
            self.clone(),
            name.into(),
            SuppliedModule::Compiled(engine, Box::new(module)),
        )
    }

    /// A command that compiles and runs `wasm` as `name` (its argv[0]), on a machine with
    /// the sandbox's packages installed. Unlike a package made from the same bytes, it
    /// installs no command: the module is not a file in the guest's `/bin`.
    #[must_use]
    pub fn command_wasm(&self, name: impl Into<String>, wasm: impl Into<Bytes>) -> Command {
        Command::module(self.clone(), name.into(), SuppliedModule::Wasm(wasm.into()))
    }

    /// Resolve and atomically add a package to this sandbox.
    ///
    /// # Errors
    ///
    /// Returns an error if the client or sandbox is closed, package resolution
    /// fails, or internal package state is unavailable.
    pub async fn install_package(&self, source: impl Into<PackageSource>) -> Result<Package> {
        self.install_package_with_options(source, PackageLoadOptions::default())
            .await
    }

    /// Load and install a package with optional acquisition progress.
    pub async fn install_package_with_options(
        &self,
        source: impl Into<PackageSource>,
        options: PackageLoadOptions,
    ) -> Result<Package> {
        self.ensure_open()?;
        let package = self
            .inner
            .client
            .packages()
            .load_with_options(source, options)
            .await?;
        self.ensure_open()?;
        if let Some(runner) = &self.inner.runner {
            runner.prepare(&package)?;
        }
        let mut packages = self
            .inner
            .packages
            .write()
            .map_err(|_| Error::InternalState {
                message: "the installed-package lock is poisoned".to_owned(),
            })?;
        if let Some(installed) = packages
            .iter()
            .find(|installed| installed.same_as(&package))
        {
            return Ok(installed.clone());
        }
        packages.push(package.clone());
        Ok(package)
    }

    /// Access the persistent `/workspace` filesystem.
    #[must_use]
    pub fn fs(&self) -> &SandboxFileSystem {
        &self.inner.fs
    }

    /// Access guest port facilities.
    #[must_use]
    pub fn ports(&self) -> Ports {
        Ports {
            sandbox: self.clone(),
        }
    }

    /// Connect to the TCP server a program of the sandbox listens with on `port`.
    ///
    /// The server is handed the connection inside the sandbox's network, and no host
    /// port is used. So this works with every network a sandbox can be given,
    /// [`crate::net::Network::offline`] included, and for a listener that is not
    /// published. The server may listen on its loopback or on every address, and is
    /// given the connection as a published port gives one that the host's own loopback
    /// made.
    ///
    /// The call does not wait for a server to start, which [`Ports::wait`] does. It
    /// waits only while the server has not taken the connections it was given before.
    ///
    /// # Errors
    ///
    /// Returns [`Error::ConnectionRefused`] when no program listens on the port, and
    /// [`Error::CapabilityUnavailable`] when the sandbox has no network of its own:
    /// networking is disabled, or a network provider carries it.
    pub async fn connect(&self, port: u16) -> Result<crate::net::GuestStream> {
        let end = self.guest_end(port).await?;
        Ok(crate::net::GuestStream::new(end.stream, end.queue))
    }

    /// Send one HTTP request to a server a program of the sandbox listens with, over a
    /// connection made as [`Sandbox::connect`] makes one.
    ///
    /// The request's URL is `http://HOST[:PORT]/path`. Its port picks the guest port,
    /// 80 when it names none, and its host only goes into the `Host` header.
    ///
    /// The response is returned once its head arrived, and its body reads the rest as
    /// it is asked for. The connection carries the one request, and closes when the
    /// body was read to its end or is dropped. A redirect is returned as it is, and
    /// nothing times the request: drop the future, or the body, to end it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidArgument`] for a URL that is not an `http://` one,
    /// [`Error::Fetch`] when the server does not answer with a response that can be
    /// read, and what [`Sandbox::connect`] returns.
    pub async fn fetch(&self, request: crate::net::Request) -> Result<crate::net::Response> {
        #[cfg(feature = "wasix")]
        {
            let port = crate::wasix::fetch::port(&request)?;
            let end = self.guest_end(port).await?;
            crate::wasix::fetch::exchange(end, request).await
        }
        #[cfg(not(feature = "wasix"))]
        {
            drop(request);
            Err(GUEST_PORT_UNAVAILABLE)
        }
    }

    /// The host's end of a new connection to the guest's server on `port`.
    async fn guest_end(&self, port: u16) -> Result<crate::runner::GuestEnd> {
        self.ensure_open()?;
        if port == 0 {
            return Err(Error::InvalidArgument {
                message: "port 0 is not a port a server listens on".to_owned(),
            });
        }
        let connecting = self
            .inner
            .runner
            .as_ref()
            .and_then(|runner| runner.connect_tcp(port))
            .ok_or(GUEST_PORT_UNAVAILABLE)?;
        let end = connecting.await?;
        // A sandbox that closed meanwhile has no program to answer.
        self.ensure_open()?;
        Ok(end)
    }

    pub(crate) fn begin_close(&self) {
        self.inner.closed.store(true, Ordering::Release);
        let starting = !self.inner.close_started.swap(true, Ordering::AcqRel);
        if starting {
            // Close answers for the processes it stops. One that has already finished
            // reports its result to its own waiters only, however long it stays referenced.
            self.inner
                .lifecycle
                .lock()
                .unwrap()
                .processes
                .retain(|entry| {
                    entry
                        .upgrade()
                        .is_some_and(|process| process.result().is_none())
                });
        }
        self.kill_registered();
        if starting {
            let inner = self.inner.clone();
            let completed = self.inner.close_result.clone();
            if let Err(error) = self.inner.client.inner.services.cleanup(async move {
                let mut failure = None;
                if let Some(runner) = &inner.runner
                    && let Err(error) = runner.close().await
                {
                    failure.get_or_insert_with(|| error.to_string());
                }
                // Registration and the admission count share a lock. Every provisional
                // launch registers its owner before releasing its admission lease.
                loop {
                    let notified = inner.changed.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if inner.lifecycle.lock().unwrap().launches == 0 {
                        break;
                    }
                    notified.await;
                }
                let processes: Vec<_> = inner
                    .lifecycle
                    .lock()
                    .unwrap()
                    .processes
                    .iter()
                    .filter_map(Weak::upgrade)
                    .collect();
                for process in processes {
                    if let Err(error) = process.close().await {
                        failure.get_or_insert_with(|| error.to_string());
                    }
                }
                if let Err(error) = inner.provider_runtime.close().await {
                    failure.get_or_insert_with(|| error.to_string());
                }
                completed.send_replace(Some(failure.map_or(Ok(()), Err)));
                Ok(())
            }) {
                self.inner
                    .close_result
                    .send_replace(Some(Err(error.to_string())));
            }
        }
    }
    /// Close the sandbox, kill its live processes, and reject future work.
    ///
    /// # Errors
    ///
    /// Returns the first failure of a process that was still running when the
    /// sandbox started closing, or of the sandbox's own cleanup. A process that
    /// had already finished reports its result only to its own waiters.
    pub async fn close(&self) -> Result<()> {
        self.begin_close();
        let mut completed = self.inner.close_result.subscribe();
        loop {
            {
                let value = completed.borrow_and_update().clone();
                if let Some(result) = value {
                    return result.map_err(|message| Error::Execution { message });
                }
            }
            completed.changed().await.map_err(|_| Error::Task {
                message: "sandbox close owner stopped".into(),
            })?;
        }
    }
    fn kill_registered(&self) {
        for process in self
            .inner
            .lifecycle
            .lock()
            .unwrap()
            .processes
            .iter()
            .filter_map(Weak::upgrade)
        {
            process.kill();
        }
    }
    pub(crate) fn admit(&self) -> Result<LaunchLease> {
        let mut state = self.inner.lifecycle.lock().unwrap();
        self.ensure_open()?;
        state.launches = state
            .launches
            .checked_add(1)
            .ok_or_else(|| Error::InternalState {
                message: "launch count exhausted".into(),
            })?;
        Ok(LaunchLease(self.inner.clone()))
    }

    pub(crate) fn ensure_open(&self) -> Result<()> {
        self.inner.client.ensure_open()?;
        if self.inner.closed.load(Ordering::Acquire) {
            Err(Error::SandboxClosed)
        } else {
            Ok(())
        }
    }

    pub(crate) fn register_process(&self, process: &Arc<ProcessControl>) -> Result<()> {
        let mut state = self
            .inner
            .lifecycle
            .lock()
            .map_err(|_| Error::InternalState {
                message: "the process registry lock is poisoned".into(),
            })?;
        state.processes.retain(|entry| entry.strong_count() != 0);
        state.processes.push(Arc::downgrade(process));
        if self.ensure_open().is_err() {
            process.kill();
        }
        Ok(())
    }
}

/// What [`Sandbox::connect`] and [`Sandbox::fetch`] answer without a network to ask.
const GUEST_PORT_UNAVAILABLE: Error = Error::CapabilityUnavailable {
    capability: "connecting to a guest port requires a sandbox network of its own",
};

/// Guest port facilities for one sandbox.
#[derive(Clone, Debug)]
pub struct Ports {
    sandbox: Sandbox,
}

/// How often [`Ports::wait`] probes the guest port.
const PORT_PROBE_INTERVAL: Duration = Duration::from_millis(50);

impl Ports {
    /// Wait until a guest TCP listener accepts connections on `port`.
    ///
    /// The probe uses the sandbox's own network policy, so it observes
    /// exactly what the guest exposed and fails with
    /// [`Error::CapabilityUnavailable`] when networking is disabled.
    ///
    /// With [`crate::net::Network::host`] or [`crate::net::Network::offline`] the
    /// sandbox's network is asked whether a program of any of its commands listens on the
    /// port, on any address, published or not. No connection is made.
    ///
    /// With a network provider, a successful probe opens and
    /// immediately closes one real TCP connection. Servers that accept only once or count
    /// connections should use an application-level readiness signal instead.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Timeout`] when the port does not accept a connection
    /// within `timeout`, and [`Error::CapabilityUnavailable`] when the
    /// sandbox has no networking.
    pub async fn wait(&self, port: u16, timeout: Duration) -> Result<()> {
        let operation = format!("guest port {port} to accept connections");
        if timeout.is_zero() {
            return Err(Error::Timeout { operation });
        }

        self.sandbox.ensure_open()?;
        let unavailable = || Error::CapabilityUnavailable {
            capability: "port probing requires sandbox networking",
        };
        let runner = self.sandbox.inner.runner.clone().ok_or_else(unavailable)?;
        // Asked once up front, so that a sandbox without a network fails at once.
        drop(runner.probe_tcp(port).ok_or_else(unavailable)?);
        let runtime = self.sandbox.inner.client.inner.runtime.clone();
        let deadline = runtime.sleep(timeout);
        let probe = Box::pin(async {
            loop {
                self.sandbox.ensure_open()?;
                let result = runner.probe_tcp(port).ok_or_else(unavailable)?.await;
                self.sandbox.ensure_open()?;
                match result {
                    Ok(()) => return Ok(()),
                    Err(NetworkError::EOPNOTSUPP) => {
                        return Err(Error::CapabilityUnavailable {
                            capability: "port probing requires sandbox networking",
                        });
                    }
                    Err(_not_yet_listening) => {}
                }
                runtime.sleep(PORT_PROBE_INTERVAL).await;
            }
        });

        match futures::future::select(probe, deadline).await {
            futures::future::Either::Left((result, _deadline)) => result,
            futures::future::Either::Right(((), _probe)) => Err(Error::Timeout { operation }),
        }
    }
}

#[derive(Default)]
struct Lifecycle {
    launches: usize,
    processes: Vec<Weak<ProcessControl>>,
}
pub(crate) struct LaunchLease(Arc<SandboxInner>);
impl Drop for LaunchLease {
    fn drop(&mut self) {
        self.0.lifecycle.lock().unwrap().launches -= 1;
        self.0.changed.notify_waiters();
    }
}
