//! WASIX, the system interface a sandbox gives its programs, as the sandbox's runner: each
//! command runs on a WASIX v2 machine of its own, with the sandbox's packages, filesystems
//! and network.

use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

pub use wasix_runtime::{Dns, Uname, UnameError};

use futures::future::{BoxFuture, LocalBoxFuture};
use wasix_runtime::{ProcessConfig, Signaller, WindowSize};

use self::{
    compiler::NativeLoader,
    guest_fs::GuestFs,
    machine::MachineConfig,
    provider_net::{NetworkCancel, ProviderNetwork},
};
use crate::{
    CommandSelector, Error, NetworkResult, Package, Result,
    command::{SuppliedModule, execution},
    fs::validate_guest_path,
    network_api::DynNetworkProvider,
    runner::{GuestEnd, Launch, Program, Runner, Running, Started, Streams},
    service::Services,
};

pub(crate) mod compiler;
pub(crate) mod fetch;
pub(crate) mod guest_fs;
mod http1;
pub(crate) mod machine;
mod module;
// The network's layers wrap a kernel backend. A native client has one on Unix, the
// kernel's host backend, and a client on its embedder's runtime is given one.
#[cfg(any(unix, not(feature = "sys")))]
mod policy_layer;
pub(crate) mod provider_net;
#[cfg(any(unix, not(feature = "sys")))]
mod routes_layer;

/// The host's terminal as a program's console ([`crate::Command::host_console`]). An
/// embedder that gives a command the host's terminal puts it in raw mode while the command
/// runs, tells the process its new size, and gives the terminal back while its own process
/// is stopped.
#[cfg(all(feature = "sys", unix))]
pub mod terminal {
    pub use wasix_runtime::terminal::{HostTerminal, RawMode, Terminal, resume, suspend};
}

/// WASIX as a sandbox's runner. Give it to [`crate::SandboxBuilder::extension`]; a sandbox that
/// is given none runs its commands on [`Wasix::default`].
#[derive(Clone, Debug)]
pub struct Wasix {
    pub(crate) user: Option<(u32, u32)>,
    pub(crate) init: bool,
    pub(crate) uname: Uname,
    pub(crate) dns: Dns,
    pub(crate) http_client: bool,
}

impl Default for Wasix {
    fn default() -> Self {
        Self {
            user: None,
            init: true,
            uname: Uname::default(),
            dns: Dns::Builtin,
            http_client: false,
        }
    }
}

impl Wasix {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The uid and gid every process starts as, who also own the sandbox's
    /// filesystems. uid 0 is root, with every capability. The default is 1:1.
    #[must_use]
    pub fn user(mut self, uid: u32, gid: u32) -> Self {
        self.user = Some((uid, gid));
        self
    }

    /// Whether a built-in init is pid 1 with each command as its child (the
    /// default), or each command is pid 1 itself, with no parent, and orphans are
    /// reaped as they exit.
    #[must_use]
    pub fn init(mut self, enabled: bool) -> Self {
        self.init = enabled;
        self
    }

    /// What `uname` reports. Unset fields keep the kernel's defaults.
    #[must_use]
    pub fn uname(mut self, uname: Uname) -> Self {
        self.uname = uname;
        self
    }

    /// Where programs resolve names; it applies when the sandbox has a network.
    /// The default is [`Dns::Builtin`].
    #[must_use]
    pub fn dns(mut self, dns: Dns) -> Self {
        self.dns = dns;
        self
    }

    /// Give guests the WASIX v1 HTTP client imports, which send through the client's
    /// HTTP client to any host. Off by default.
    #[must_use]
    pub fn http_client(mut self, enabled: bool) -> Self {
        self.http_client = enabled;
        self
    }
}

/// Runs WASIX and WASI programs, package commands and guest files, for one sandbox.
pub(crate) struct WasixRunner {
    /// The sandbox's resources and its [`Wasix`], checked.
    config: MachineConfig,
    services: Services,
    network_provider: Option<DynNetworkProvider>,
    /// Probes own a separate existing provider group. Every machine receives its own
    /// group from this same immutable provider choice.
    probe_network: Option<Arc<ProviderNetwork>>,
    /// The sandbox's network: one namespace for every command, made with the sandbox.
    network: Arc<wlk_vnet::Net>,
    /// The sandbox's published ports, bound from its creation until it closes.
    publications: Mutex<Vec<Box<dyn wlk_vnet::Publication>>>,
    /// The port a guest's server sees the host's next connection come from
    /// ([`Runner::connect_tcp`]).
    host_port: std::sync::atomic::AtomicU16,
    /// Ends the connections the network's routes serve and the waits for its policies'
    /// functions.
    #[cfg(any(unix, not(feature = "sys")))]
    routes: Arc<routes_layer::Stop>,
}

#[cfg(any(unix, not(feature = "sys")))]
impl Drop for WasixRunner {
    fn drop(&mut self) {
        self.routes.stop();
    }
}

impl WasixRunner {
    /// The runner of a new sandbox. Its network is made here and its published ports are
    /// bound, so a host address that is taken fails the sandbox's creation.
    pub(crate) fn new(
        config: MachineConfig,
        network_provider: Option<DynNetworkProvider>,
        services: Services,
        runtime: &dyn crate::Runtime,
    ) -> Result<Arc<Self>> {
        let probe_network = network_provider
            .as_ref()
            .map(|provider| ProviderNetwork::new(provider.clone(), services.clone()));
        #[cfg(any(unix, not(feature = "sys")))]
        let routes = routes_layer::RouteHost {
            addresses: Arc::default(),
            rules: config.rules.clone(),
            http: runtime.http_client(),
            services: services.clone(),
            stop: Arc::default(),
        };
        #[cfg(any(unix, not(feature = "sys")))]
        let network = sandbox_network(&config, network_provider.is_some(), &routes, runtime)?;
        #[cfg(all(feature = "sys", not(unix)))]
        let network = {
            let _ = runtime;
            sandbox_network(&config, network_provider.is_some())
        };
        let publications = config
            .publications
            .iter()
            .map(|&(host, guest_port, protocol)| {
                let guest = SocketAddr::from(([0, 0, 0, 0], guest_port));
                match protocol {
                    crate::PortProtocol::Tcp => network.publish(host, guest),
                    crate::PortProtocol::Udp => network.publish_udp(host, guest),
                }
                .map_err(|error| Error::InvalidArgument {
                    message: format!("cannot publish {host} to guest port {guest_port}: {error}"),
                })
            })
            .collect::<Result<_>>();
        // A host network the runtime opened ends when its sandbox closes, and there will
        // be no sandbox.
        #[cfg(any(unix, not(feature = "sys")))]
        if publications.is_err() {
            routes.stop.stop();
        }
        let publications = publications?;
        Ok(Arc::new(Self {
            config,
            services,
            network_provider,
            probe_network,
            network,
            publications: Mutex::new(publications),
            host_port: std::sync::atomic::AtomicU16::new(0),
            #[cfg(any(unix, not(feature = "sys")))]
            routes: routes.stop,
        }))
    }

    /// The network for one command's machine, and its provider scope. The network is the
    /// sandbox's, the same namespace for every command. With a provider the command gets a
    /// view of it: the namespace is shared, and what the command sends out of it goes to
    /// the command's own group of provider work, which ends with the command.
    fn run_network(&self) -> (Arc<wlk_vnet::Net>, Option<Arc<ProviderNetwork>>) {
        match &self.network_provider {
            Some(provider) => {
                let scope = ProviderNetwork::new(provider.clone(), self.services.clone());
                let backend = scope.clone() as Arc<dyn wlk_vnet::Backend>;
                (self.network.view(Some(backend)), Some(scope))
            }
            None => (self.network.clone(), None),
        }
    }

    /// Whether a program of the sandbox listens on TCP `port`, on any address. The
    /// sandbox's network is asked; no connection is made.
    fn guest_listens(&self, port: u16) -> bool {
        [
            SocketAddr::from(([0, 0, 0, 0], port)),
            SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, port)),
        ]
        .into_iter()
        .any(|guest| self.network.inbound_sink(guest).poll_room(None) != wlk_vnet::Room::Gone)
    }
}

/// The first of the ports a guest's server sees the host's connections come from: the
/// range a system gives to the connections it opens.
const HOST_PORTS: u16 = 49152;

/// How many times in one poll a connection is offered to a listener that had room for it
/// and gave the room to another, before its task lets others run.
const OFFERS: u32 = 8;

/// Connects to the guest listener on TCP `port` of `network`, from the host's loopback
/// `source` port: the listener is handed one end of a connection that is in memory, as a
/// published port hands it the connections its host listener took.
///
/// A listener on the IPv4 wildcard or loopback address is asked first, then one on the
/// IPv6 ones. With none the connection is refused; with one whose queue is full it waits
/// for room.
async fn guest_connect(network: Arc<wlk_vnet::Net>, port: u16, source: u16) -> Result<GuestEnd> {
    use std::{net::Ipv6Addr, task::Poll};
    use wlk_vnet::{MemoryStream, Room};
    use wlk_wait::{PollMask, PollTable, WaitQueue};

    // The guest address a wildcard stands for, and the host's address as the guest sees
    // it: loopback, which a listener on the guest's loopback is reached from too.
    let ends = [
        (
            SocketAddr::from(([0, 0, 0, 0], port)),
            SocketAddr::from(([127, 0, 0, 1], port)),
            SocketAddr::from(([127, 0, 0, 1], source)),
        ),
        (
            SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)),
            SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
            SocketAddr::from((Ipv6Addr::LOCALHOST, source)),
        ),
    ]
    .map(|(any, guest, host)| (network.inbound_sink(any), guest, host));
    let mut registrations = Vec::new();
    futures::future::poll_fn(|cx| {
        registrations.clear();
        let mut register = |queue: &WaitQueue, _: PollMask| {
            registrations.push(queue.add(Arc::new(provider_net::TaskWake(cx.waker().clone()))));
        };
        let interest = PollMask::IN | PollMask::OUT | PollMask::ERR | PollMask::HUP;
        let mut full = false;
        for (sink, guest, host) in &ends {
            // A listener that has room when it is asked may have none when it is given
            // the connection, because another connection took it in between. It is
            // asked again then, and says that it is full, or gone, which is what the
            // call goes by. After a few such turns in one poll the task steps aside.
            for offer in 0.. {
                match sink.poll_room(Some(&mut PollTable::new(interest, &mut register))) {
                    Room::Gone => break,
                    Room::Full => {
                        full = true;
                        break;
                    }
                    Room::Ready => {
                        let [theirs, ours] = [WaitQueue::new(), WaitQueue::new()];
                        let [stream, stream_end] =
                            MemoryStream::pair([*guest, *host], [theirs.clone(), ours.clone()]);
                        if sink.incoming(stream, theirs) {
                            return Poll::Ready(Ok(GuestEnd {
                                stream: stream_end,
                                queue: ours,
                            }));
                        }
                    }
                }
                if offer == OFFERS {
                    full = true;
                    cx.waker().wake_by_ref();
                    break;
                }
            }
        }
        if full {
            Poll::Pending
        } else {
            Poll::Ready(Err(Error::ConnectionRefused { port }))
        }
    })
    .await
}

/// A sandbox's network namespace, as its exit and layers say (`config`), or as a provider
/// needs it (`provider`): the namespace then has no backend of its own, and each command's
/// view brings one.
#[cfg(any(unix, not(feature = "sys")))]
fn sandbox_network(
    config: &MachineConfig,
    provider: bool,
    routes: &routes_layer::RouteHost,
    runtime: &dyn crate::Runtime,
) -> Result<Arc<wlk_vnet::Net>> {
    use wlk_vnet::{Net, NetConfig};
    if config.native_network {
        return host_network(config, routes, runtime);
    }
    // Around `offline()` the layers that answer are all there is to reach: a route, and a
    // policy's function, which may answer a name with an address of its own. Lists alone
    // have nothing to decide, since nothing leaves.
    let answers = |layer: &machine::NetLayer| match layer {
        machine::NetLayer::Routes(_) => true,
        machine::NetLayer::Policy(rules) => rules.resolve.is_some() || rules.connect.is_some(),
    };
    if config.offline && config.layers.iter().any(answers) {
        let mut net = NetConfig::host_default();
        net.policy.clone_from(&config.rules);
        return Ok(Net::new(
            net,
            Some(layered(
                Arc::new(routes_layer::NoExit),
                &config.layers,
                routes,
            )),
        ));
    }
    Ok(plain_network(config, provider))
}

/// As above, for a native client off Unix, which has no host network and builds no layers.
#[cfg(all(feature = "sys", not(unix)))]
fn sandbox_network(config: &MachineConfig, provider: bool) -> Arc<wlk_vnet::Net> {
    plain_network(config, provider)
}

/// The embedder's namespace, or one with no backend of its own: a provider's, loopback only,
/// or none at all.
fn plain_network(config: &MachineConfig, provider: bool) -> Arc<wlk_vnet::Net> {
    use wlk_vnet::{Net, NetConfig};
    if let Some(namespace) = &config.namespace {
        return namespace.0.clone();
    }
    let net = if provider {
        let mut net = NetConfig::host_default();
        net.auto_publish = wlk_vnet::AutoPublish {
            other: Some(wlk_vnet::HostAddr::Unspecified),
            ..Default::default()
        };
        config.dns.apply(&mut net);
        net.policy.clone_from(&config.rules);
        net
    } else {
        // Loopback only. `offline()` has it, and a policy's lists around it have nothing to
        // decide, since nothing leaves. With no network at all, no socket is admitted.
        let policy = if config.offline {
            config.rules.clone()
        } else {
            Some(Arc::new(DisabledNetwork) as Arc<dyn wlk_vnet::NetworkPolicy>)
        };
        NetConfig {
            policy,
            ..NetConfig::default()
        }
    };
    Net::new(net, None)
}

/// The host network, as a machine builds it for itself, with the sandbox's layers around
/// the host backend. On a native client without a host backend there is only loopback, as
/// there.
#[cfg(any(unix, not(feature = "sys")))]
fn host_network(
    config: &MachineConfig,
    routes: &routes_layer::RouteHost,
    runtime: &dyn crate::Runtime,
) -> Result<Arc<wlk_vnet::Net>> {
    use wlk_vnet::{Net, NetConfig};
    let Some(host) = host_backend(routes, runtime)? else {
        let policy = config.rules.clone();
        return Ok(Net::new(
            NetConfig {
                policy,
                ..NetConfig::default()
            },
            None,
        ));
    };
    let backend = layered(host, &config.layers, routes);
    let mut net = NetConfig::host_default();
    net.policy.clone_from(&config.rules);
    net.auto_publish = config.auto_publish;
    config.dns.apply(&mut net);
    Ok(Net::new(net, Some(backend)))
}

/// The backend `host()` exits through: the one the client's runtime opens for this
/// sandbox ([`crate::Runtime::open_host_network`]), or else the kernel's own host sockets,
/// which a native client has.
#[cfg(any(unix, not(feature = "sys")))]
fn host_backend(
    routes: &routes_layer::RouteHost,
    runtime: &dyn crate::Runtime,
) -> Result<Option<Arc<dyn wlk_vnet::Backend>>> {
    let stop = routes.stop.clone();
    let closed = Box::pin(async move { stop.stopped().await });
    if let Some(backend) = runtime.open_host_network(closed) {
        return Ok(Some(backend));
    }
    #[cfg(feature = "sys")]
    {
        let resolver = wlk_vnet_host::ResolverConfig::default();
        let host = wlk_vnet_host::HostBackend::with_resolver(resolver).ok();
        Ok(host.map(|host| host as Arc<dyn wlk_vnet::Backend>))
    }
    #[cfg(not(feature = "sys"))]
    Err(Error::CapabilityUnavailable {
        capability: "the host network, which this client's runtime does not open",
    })
}

/// The backend the network's layers make around `exit`, innermost first, so the last
/// one is the one the guest meets.
#[cfg(any(unix, not(feature = "sys")))]
fn layered(
    exit: Arc<dyn wlk_vnet::Backend>,
    layers: &[machine::NetLayer],
    routes: &routes_layer::RouteHost,
) -> Arc<dyn wlk_vnet::Backend> {
    use machine::NetLayer;
    type Layered = Arc<dyn wlk_vnet::Backend>;
    let policy = |inner: Layered, rules: &crate::net::Rules| -> Layered {
        let work = policy_layer::Work {
            services: routes.services.clone(),
            stop: routes.stop.clone(),
            sandbox: routes.rules.clone(),
        };
        policy_layer::PolicyLayer::new(inner, rules.clone(), work)
    };
    let mut backend = exit;
    let mut innermost = true;
    for (at, layer) in layers.iter().enumerate() {
        backend = match layer {
            NetLayer::Policy(rules) => policy(backend, rules),
            NetLayer::Routes(table) => {
                // The policies around a `routes` layer see a routed name's address in
                // the sandbox. What the layer sends on to the name's real address they
                // decide here, as layers of their own with the same lists.
                let around = &layers[at + 1..];
                let onward = around
                    .iter()
                    .fold(backend.clone(), |inner, layer| match layer {
                        NetLayer::Policy(rules) => policy(inner, rules),
                        NetLayer::Routes(_) => inner,
                    });
                let host = routes.clone();
                let layer =
                    routes_layer::RoutesLayer::new(backend, onward, table.clone(), host, innermost);
                innermost = false;
                layer
            }
        };
    }
    backend
}

impl Runner for WasixRunner {
    fn prepare(&self, package: &Package) -> Result<()> {
        layout(package).map(drop)
    }

    fn start(&self, launch: Launch) -> LocalBoxFuture<'static, Result<Started>> {
        let (networking, network_scope) = self.run_network();
        Box::pin(start(
            self.config.clone(),
            networking,
            network_scope,
            launch,
        ))
    }

    fn probe_tcp(&self, port: u16) -> Option<BoxFuture<'static, NetworkResult<()>>> {
        if self.config.native_network || self.config.offline {
            let listening = self.guest_listens(port);
            return Some(Box::pin(async move {
                listening
                    .then_some(())
                    .ok_or(crate::NetworkError::ECONNREFUSED)
            }));
        }
        let network = self.probe_network.clone()?;
        let peer = SocketAddr::from(([127, 0, 0, 1], port));
        let local = SocketAddr::from(([0, 0, 0, 0], 0));
        Some(Box::pin(
            async move { network.probe_tcp(local, peer).await },
        ))
    }

    fn connect_tcp(&self, port: u16) -> Option<BoxFuture<'static, Result<GuestEnd>>> {
        if !(self.config.native_network || self.config.offline) {
            return None;
        }
        // One after another through the range, as a system picks them.
        let turn = self
            .host_port
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let source = HOST_PORTS + turn % (u16::MAX - HOST_PORTS + 1);
        Some(Box::pin(guest_connect(self.network.clone(), port, source)))
    }

    fn close(&self) -> BoxFuture<'static, io::Result<()>> {
        self.publications.lock().unwrap().clear();
        #[cfg(any(unix, not(feature = "sys")))]
        self.routes.stop();
        let network = self.probe_network.clone();
        Box::pin(async move {
            match network {
                Some(network) => network.close().await,
                None => Ok(()),
            }
        })
    }
}

#[derive(Debug)]
struct DisabledNetwork;
impl wlk_vnet::NetworkPolicy for DisabledNetwork {
    fn allows_socket(&self, _address: SocketAddr, _direction: wlk_vnet::PolicyDirection) -> bool {
        false
    }
    fn allows_domain(&self, _domain: &str) -> bool {
        false
    }
    fn resolved_domain(&self, _domain: &str, _addresses: &[std::net::IpAddr]) {}
}

// Inspect original atom bytes, never the container.
// Parse the whole module before positively selecting the private entry profile.
fn import_free_command(bytes: &[u8]) -> Result<bool> {
    // Scripts and other interpreter inputs keep the existing spawn_file path.
    if !bytes.starts_with(b"\0asm\x01\0\0\0") {
        return Ok(false);
    }
    let mut import_free = true;
    for payload in wasmparser::Parser::new(0).parse_all(bytes) {
        match payload.map_err(execution)? {
            wasmparser::Payload::Version { encoding, .. }
                if encoding != wasmparser::Encoding::Module =>
            {
                return Ok(false);
            }
            wasmparser::Payload::ImportSection(imports) => {
                for import in imports.into_imports() {
                    import.map_err(execution)?;
                    import_free = false;
                }
            }
            _ => {}
        }
    }
    Ok(import_free)
}

/// What a machine installs `package` from: its volumes and commands, laid out. WASIX works
/// it out the first time it meets the package and keeps it on the package, so that every
/// machine shares the filesystems it opens. `None` for a package built in memory.
fn layout(package: &Package) -> Result<Option<Arc<wasix_runtime::ResolvedLayout>>> {
    let Some(source) = &package.inner.binary.source else {
        return Ok(None);
    };
    let prepared = &package.inner.prepared;
    if prepared.get().is_none() {
        let layout = wasix_runtime::preflight_resolved_filesystem(
            &source.containers,
            &source.resolved,
            source.local,
        )
        .and_then(|()| {
            wasix_runtime::ResolvedLayout::from_parts(
                &source.resolved,
                &source.containers,
                &package.inner.binary.commands,
                source.local,
                None,
            )
        })
        .map_err(|error| Error::PackageLoad {
            package_source: package.id(),
            message: error.to_string(),
        })?;
        // Two sandboxes may get here at once. Both use the layout that was kept first.
        let _ = prepared.set(Arc::new(layout));
    }
    prepared
        .get()
        .cloned()
        .and_then(|prepared| prepared.downcast::<wasix_runtime::ResolvedLayout>().ok())
        .map(Some)
        .ok_or_else(|| Error::InternalState {
            message: "another runner prepared this package".to_owned(),
        })
}

fn vfs_error(error: wlk_abi::Errno) -> Error {
    execution(format!("filesystem provider: {error:?}"))
}

async fn start(
    config: MachineConfig,
    networking: Arc<wlk_vnet::Net>,
    network_scope: Option<Arc<ProviderNetwork>>,
    launch: Launch,
) -> Result<Started> {
    let Launch {
        command: this,
        program,
        packages,
        streams,
        terminal,
        extensions,
        requests,
    } = launch;
    let wasmer_extension::CommandRequests {
        engines,
        kills,
        guest_stack_size,
        compiler,
        ..
    } = requests;
    let (selected, guest_path, module) = match program {
        Program::Command { package, name } => (Some((package, name)), None, None),
        Program::GuestPath(path) => (None, Some(path), None),
        Program::Module(module) => (None, None, Some(module)),
    };
    let initial_command =
        match (&selected, &module) {
            (_, Some(SuppliedModule::Wasm(wasm))) => import_free_command(wasm)?,
            (Some((package, name)), _) => {
                let command = package.inner.binary.get_command(name).ok_or_else(|| {
                    Error::CommandNotFound {
                        command: name.clone(),
                    }
                })?;
                import_free_command(command.atom().as_ref())?
            }
            _ => false,
        };
    let Streams {
        stdin: input,
        stdout,
        stderr,
        inherited_stdin,
    } = streams;
    #[cfg(not(all(feature = "sys", unix)))]
    let _ = inherited_stdin;
    let stdio = wasix_runtime::Stdio {
        stdin: input.clone(),
        stdout: stdout.clone(),
        stderr: stderr.clone(),
    };
    let providers = this.sandbox.inner.provider_runtime.fork();
    let client = &this.sandbox.inner.client.inner;
    // The command's own engines, if its extensions asked to change them.
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    let client_engines = engines.is_empty();
    let loader = NativeLoader::new(client, engines);
    // What a package records of a command's module picks its engine, as its recorded hash
    // keys it in the cache: neither reads the module again.
    for command in packages
        .iter()
        .flat_map(|package| &package.inner.binary.commands)
    {
        let hash = command.hash().as_bytes().try_into().ok();
        if let (Some(hash), Some(features)) = (
            hash.and_then(wasix_load::ContentHash::new),
            command.wasm_features(),
        ) {
            loader.record_features(hash, features);
        }
    }
    // What an extension compiles goes through this command's loader, as its programs do.
    // A JavaScript engine compiles on the worker that asks, which cannot wait here.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (loader, hint) = (loader.clone(), client.engine.clone());
        compiler.bind(move |wasm| loader.compile_raw(&hint, wasm).map_err(Into::into));
    }
    #[cfg(target_arch = "wasm32")]
    let _ = compiler;
    let mut builder = wasix_runtime::MachineBuilder::new(client.services.host())
        .wasix1_initial_command(initial_command)
        .loader(loader.clone());
    // Extension-specific engines keep their command-local preparation.
    #[cfg(all(feature = "sys", not(target_arch = "wasm32")))]
    if client_engines {
        builder = builder.dylink_cache(client.wasix.dylink_cache.clone());
    }
    #[cfg(feature = "sys")]
    if let Some(executor) =
        guest_stack_size.and_then(|bytes| machine::GuestStacks::executor(&client.services, bytes))
    {
        builder = builder.task_executor(executor);
    }
    #[cfg(not(feature = "sys"))]
    let _ = guest_stack_size;
    builder = builder.network(networking);
    let builder = config.configure(builder, &client.runtime);
    let mut builder = extensions.into_iter().fold(builder, |builder, extension| {
        builder.instantiation_hook(Arc::new(extension))
    });
    if let Some(options) = terminal {
        builder = builder
            .console_input_eof(wasix_runtime::ConsoleInputEof::Finite)
            .console_stdio_outputs(true)
            .console(
                wasix_runtime::Console {
                    input: input.clone(),
                    output: stdout.clone(),
                    size: wasix_runtime::WindowSize {
                        cols: options.columns as u16,
                        rows: options.rows as u16,
                        ..Default::default()
                    },
                },
                [true; 3],
            );
    }
    // Whether the process has a console, the SDK's or the host's terminal.
    #[allow(unused_mut)]
    let mut console = terminal.is_some();
    #[cfg(all(feature = "sys", unix))]
    if this.host_console
        && inherited_stdin
        && let Some(terminal) = wasix_runtime::terminal::HostTerminal::detect()
    {
        let stdio = wasix_runtime::Stdio {
            stdin: input.clone(),
            stdout: stdout.clone(),
            stderr: stderr.clone(),
        };
        let (host_console, fds) = terminal.console(&stdio).map_err(execution)?;
        builder = builder.console(host_console, fds);
        console = true;
    }
    let mut machine = builder.build();
    let prepare = async {
        // A package the sandbox does not hold, such as a command's own, is met here.
        let layouts = packages.iter().map(layout).collect::<Result<Vec<_>>>()?;
        let mut commands = Vec::with_capacity(packages.len());
        let mut roots = Vec::with_capacity(packages.len());
        for package in &packages {
            commands.push(
                package
                    .inner
                    .binary
                    .commands
                    .iter()
                    .map(|command| (command.name().to_owned(), command.atom().clone()))
                    .collect::<Vec<_>>(),
            );
            let root = if let Some(root) = &package.inner.binary.root {
                Some(
                    GuestFs::new(root.clone(), crate::MountMode::ReadOnly, providers.clone())
                        .await
                        .map_err(vfs_error)?
                        as Arc<dyn wasix_runtime::Filesystem>,
                )
            } else {
                None
            };
            roots.push(root);
        }
        let machine_config = &config;
        // The sandbox's own commands come first, so they win over every package's.
        let overrides = (!machine_config.commands.is_empty()).then(|| {
            wasix_runtime::PackageInstallSource::Memory {
                commands: &machine_config.commands,
                root: None,
            }
        });
        let sources = overrides
            .into_iter()
            .chain(
                layouts
                    .iter()
                    .enumerate()
                    .map(|(index, layout)| match layout {
                        Some(layout) => wasix_runtime::PackageInstallSource::Resolved(layout),
                        None => wasix_runtime::PackageInstallSource::Memory {
                            commands: &commands[index],
                            root: roots[index].clone(),
                        },
                    }),
            )
            .collect::<Vec<_>>();
        let mut root_overlays = Vec::new();
        for package in packages.iter().rev() {
            for (guest, host) in &package.inner.binary.host_mounts {
                if guest == "/" {
                    root_overlays.push(machine.host_dir_layer(host).map_err(execution)?);
                }
            }
        }
        // The sandbox's host directories at `/` go above the packages'.
        for mount in &machine_config.host_mounts {
            if mount.guest == "/" {
                root_overlays.push(machine.host_dir_layer(&mount.host).map_err(execution)?);
            }
        }
        wasix_runtime::install_package_sources_with_root_overlays(
            &mut machine,
            &sources,
            &root_overlays,
        )
        .await
        .map_err(execution)?;
        for package in packages.iter().rev() {
            for (guest, host) in &package.inner.binary.host_mounts {
                if guest != "/" {
                    machine
                        .mount_host_dir(guest, host, false)
                        .await
                        .map_err(execution)?;
                }
            }
        }
        // Over the packages' volumes, in order: a later one at a path covers an
        // earlier one.
        for mount in &machine_config.host_mounts {
            if mount.guest != "/" {
                machine
                    .mount_host_dir(&mount.guest, &mount.host, mount.read_only)
                    .await
                    .map_err(|error| {
                        execution(format!(
                            "cannot map {} to {}: {error}",
                            mount.host.display(),
                            mount.guest
                        ))
                    })?;
            }
        }
        if machine_config.workspace {
            let workspace = GuestFs::new(
                this.sandbox.inner.workspace.clone(),
                crate::MountMode::ReadWrite,
                providers.clone(),
            )
            .await
            .map_err(vfs_error)?;
            machine
                .mount("/workspace", workspace, false)
                .await
                .map_err(execution)?;
        }
        for mount in &this.sandbox.inner.mounts {
            let filesystem = GuestFs::new(mount.filesystem.clone(), mount.mode, providers.clone())
                .await
                .map_err(vfs_error)?;
            machine
                .mount(
                    &mount.guest_path.to_string_lossy(),
                    filesystem,
                    mount.mode == crate::MountMode::ReadOnly,
                )
                .await
                .map_err(execution)?;
        }
        let command = selected
            .as_ref()
            .map(|(package, name)| {
                package
                    .inner
                    .binary
                    .get_command(name)
                    .ok_or_else(|| Error::CommandNotFound {
                        command: name.clone(),
                    })
            })
            .transpose()?;
        let annotation = match command {
            Some(command) => command.metadata().wasi().map_err(execution)?,
            None => None,
        };
        // The sandbox's values, then the command's in the order set; a later value for
        // a name replaces an earlier one.
        let mut env: Vec<(String, String)> = this.sandbox.inner.env.clone().into_iter().collect();
        for (key, value) in &this.env {
            env.retain(|(existing, _)| existing != key);
            env.push((key.clone(), value.clone()));
        }
        let explicit = env.len();
        let mut config = ProcessConfig {
            args: this.args.clone(),
            env: env
                .into_iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect(),
            stdio,
        };
        let name = match (&selected, &guest_path, &this.selector) {
            (Some((_, name)), _, _) => name.as_str(),
            (None, Some(path), _) => path.as_str(),
            (None, None, CommandSelector::Name(name)) => name.as_str(),
            (None, None, _) => unreachable!("a supplied module is named"),
        };
        let annotated_dir = wasix_runtime::command_config(name, annotation.as_ref(), &mut config)
            .map_err(execution)?;
        if let Some(arg0) = &this.arg0 {
            config.args[0].clone_from(arg0);
        }
        // `wasmer run`'s order: the explicit directory, the command's annotation, the
        // caller's default, then the workspace.
        let dir = match (&this.current_dir, annotated_dir, &this.default_dir) {
            (Some(dir), _, _) => validate_guest_path(dir)?.to_string_lossy().into_owned(),
            (None, Some(dir), _) => dir,
            (None, None, Some(dir)) => validate_guest_path(dir)?.to_string_lossy().into_owned(),
            (None, None, None) if machine_config.workspace => "/workspace".to_owned(),
            (None, None, None) => "/".to_owned(),
        };
        machine.set_working_dir(dir);
        // `wasmer run`'s order: the machine's defaults (`HOME`, `PATH`) a name does not
        // replace, the annotation's values, then the explicit ones.
        let key = |entry: &str| {
            entry
                .split_once('=')
                .map_or(entry, |(key, _)| key)
                .to_owned()
        };
        let defaults: Vec<String> = machine
            .default_env()
            .into_iter()
            .filter(|entry| !config.env.iter().any(|set| key(set) == key(entry)))
            .collect();
        let annotated = config.env.split_off(explicit);
        config.env = defaults
            .into_iter()
            .chain(annotated)
            .chain(std::mem::take(&mut config.env))
            .collect();
        // A package command's image carries the SHA-256 its package records, which
        // keys its module in the cache without hashing the atom again.
        let to_compile = match (&module, command) {
            (Some(SuppliedModule::Wasm(wasm)), _) => {
                Some(wasix_runtime::Image::copied(wasm.to_vec()))
            }
            (None, Some(command)) if initial_command => {
                let hash = command.hash().as_bytes().try_into().ok();
                let image = wasix_runtime::Image::shared(Arc::new(command.atom().clone()));
                Some(image.with_content_hash(wasix_load::ContentHash::cell(hash)))
            }
            _ => None,
        };
        let initial_module = match (&module, to_compile) {
            (Some(SuppliedModule::Compiled(engine, module)), _) => {
                Some((engine.clone(), (**module).clone()))
            }
            (_, Some(image)) => {
                let (engine, module, analysis) = loader
                    .compile_on_thread(
                        &*this.sandbox.inner.client.inner.services.host(),
                        this.sandbox.inner.client.inner.engine.clone(),
                        image,
                    )
                    .await
                    .map_err(execution)?;
                machine.set_module_analysis(&module, analysis);
                Some((engine, module))
            }
            (_, None) => None,
        };
        Ok::<_, Error>((config, initial_module))
    }
    .await;
    let (config, initial_module) = match prepare {
        Ok(prepared) => prepared,
        Err(error) => {
            machine.shutdown().await;
            drop(machine);
            if let Some(network) = &network_scope {
                network.cancel();
                let _ = network.close().await;
            }
            let _ = providers.close().await;
            return Err(error);
        }
    };
    let machine = Arc::new(machine);
    let started = if let Some((engine, module)) = initial_module {
        wasix_runtime::spawn(machine.clone(), engine, module, config).await
    } else {
        let file = match (&selected, guest_path) {
            (Some((_, name)), _) => format!("/bin/{name}"),
            (None, Some(path)) => path,
            (None, None) => unreachable!("a command is a package's or a path"),
        };
        wasix_runtime::spawn_file(
            machine.clone(),
            this.sandbox.inner.client.inner.engine.clone(),
            file,
            config,
        )
        .await
    };
    let run = match started {
        Ok(run) => run,
        Err(error) => {
            machine.shutdown().await;
            drop(machine);
            if let Some(network) = &network_scope {
                network.cancel();
                let _ = network.close().await;
            }
            let _ = providers.close().await;
            return Err(execution(error));
        }
    };
    let handles = Arc::new(Handles {
        id: run.id(),
        observer: run.observer(),
        signaller: Mutex::new(Some(run.signaller())),
        network: network_scope
            .as_ref()
            .map(|network| network.cancel_handle()),
        kills: Mutex::new(kills),
    });
    let running = handles.clone();
    let finished = Box::pin(async move {
        let mut result = run.wait().await;
        machine.shutdown().await;
        drop(run);
        handles.release();
        drop(machine);
        if let Some(network) = network_scope {
            if result.is_err() {
                network.cancel();
            }
            if let Err(error) = network.close().await
                && result.is_ok()
            {
                result = Err(error.to_string());
            }
        }
        if let Err(error) = providers.close().await
            && result.is_ok()
        {
            result = Err(error.to_string());
        }
        result
    });
    Ok(Started {
        running,
        console,
        finished,
    })
}

/// The machine's handles into one run.
struct Handles {
    id: u32,
    observer: wasix_runtime::RunObserver,
    signaller: Mutex<Option<Signaller>>,
    network: Option<NetworkCancel>,
    /// What the command's extensions stop when it is killed
    /// ([`crate::CommandScope::on_kill`]).
    kills: Mutex<Vec<Arc<dyn Fn() + Send + Sync>>>,
}

impl Handles {
    fn with_signaller<T>(&self, f: impl FnOnce(&Signaller) -> T) -> Option<T> {
        self.signaller.lock().unwrap().as_ref().map(f)
    }
}

impl Running for Handles {
    fn id(&self) -> u32 {
        self.id
    }

    fn exited(&self) -> bool {
        self.observer.observed_result().is_some()
    }

    fn signal(&self, signal: i32) -> io::Result<()> {
        self.with_signaller(|signaller| signaller.signal(signal))
            .transpose()
            .map(|_| ())
    }

    fn signal_foreground(&self, signal: i32) -> io::Result<bool> {
        self.with_signaller(|signaller| signaller.signal_foreground(signal))
            .transpose()
            .map(|pending| pending.unwrap_or(false))
    }

    fn foreground_pending(&self, signal: i32) -> bool {
        self.with_signaller(|signaller| signaller.foreground_pending(signal))
            .unwrap_or(false)
    }

    fn hang_up_console(&self) {
        self.with_signaller(Signaller::console_hangup);
    }

    fn resize_console(&self, columns: u32, rows: u32) {
        // The canonical Linux winsize representation is u16; keep public u32 input.
        self.with_signaller(|signaller| {
            signaller.console_resize(WindowSize {
                cols: columns as u16,
                rows: rows as u16,
                xpixel: 0,
                ypixel: 0,
            });
        });
    }

    fn cancel(&self) {
        if let Some(network) = &self.network {
            network.cancel();
        }
    }

    #[cfg(test)]
    fn cancel_requested(&self) -> bool {
        self.network.as_ref().is_some_and(NetworkCancel::requested)
    }

    fn kill(&self) {
        let _ = self.signal(9);
        if self.observer.observed_result().is_none() {
            // Called unlocked: an extension may end the program from inside its callback.
            let kills = self.kills.lock().unwrap().clone();
            for kill in kills {
                kill();
            }
        }
    }

    fn release(&self) {
        self.signaller.lock().unwrap().take();
        self.kills.lock().unwrap().clear();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn initial_command_classification_preserves_interpreter_and_imported_inputs() {
        use super::import_free_command;
        assert!(!import_free_command(b"#!/bin/sh\nexit 0\n").unwrap());
        assert!(!import_free_command(b"\0asm\x0d\0\x01\0").unwrap());
        let raw = wat::parse_str(
            r#"(module (memory (export "memory") 1)
            (func (export "_start")))"#,
        )
        .unwrap();
        assert!(import_free_command(&raw).unwrap());
        let imported = wat::parse_str(
            r#"(module
            (import "foreign" "callback" (func))
            (memory (export "memory") 1) (func (export "_start")))"#,
        )
        .unwrap();
        assert!(!import_free_command(&imported).unwrap());
        assert!(import_free_command(b"\0asm\x01\0\0\0\x01\x80").is_err());
    }

    #[cfg(all(
        feature = "sys",
        not(any(target_arch = "wasm32", target_os = "windows"))
    ))]
    #[tokio::test(flavor = "multi_thread")]
    async fn dylink_cache_reuses_preparation_but_keeps_each_command_private() -> crate::Result<()> {
        use crate::{
            CacheConfig, CommandScope, InstanceAttachment, InstanceContext, InstanceExtension,
            PackageDefinition, Wasmer, WasmerConfig,
        };
        use std::sync::Arc;
        use wasmer::{Imports, Module, RuntimeError, StoreMut};

        struct Custom;
        impl InstanceExtension for Custom {
            fn prepare_imports(
                &self,
                _: &Module,
                _: &mut StoreMut<'_>,
                _: &Arc<dyn InstanceContext>,
                _: &mut Imports,
            ) -> Result<Option<Box<dyn InstanceAttachment>>, RuntimeError> {
                Ok(None)
            }
        }

        // The startup fixture in wasix-runtime/tests/commands.rs, with a counter
        // to distinguish a freshly bound library from one sharing a live global.
        let main = wat::parse_str(
            r#"(module
            (@custom "dylink.0" "\01\05\80\04\00\00\00\02\09\01\07side.so")
            (import "env" "memory" (memory 1 65536 shared))
            (import "env" "__indirect_function_table" (table 3 funcref))
            (import "env" "side_value" (func $side (result i32)))
            (import "wasixv2" "exit_group" (func $exit (param i32)))
            (global (export "__stack_pointer") (mut i32) (i32.const 131072))
            (export "__indirect_function_table" (table 0))
            (func (export "_start") call $side call $exit))"#,
        )
        .unwrap();
        let definition = |initial: i32| {
            let side = wat::parse_str(format!(
                r#"(module
                (@custom "dylink.0" "\01\05\80\04\00\00\00")
                (import "env" "memory" (memory 1 65536 shared))
                (global $counter (mut i32) (i32.const {initial}))
                (func (export "side_value") (result i32)
                    global.get $counter i32.const 1 i32.add global.set $counter
                    global.get $counter))"#
            ))
            .unwrap();
            let mut package = PackageDefinition::from_wasm(main.clone().into());
            package.files.insert("/lib/side.so".into(), side.into());
            package
        };
        let state = tempfile::TempDir::new()?;
        let config = WasmerConfig {
            cache: CacheConfig {
                root: state.path().to_owned(),
                compiled_modules: false,
            },
            ..Default::default()
        };
        let client = Wasmer::with_config(config.clone())?;
        let other = Wasmer::with_config(config)?;
        let package = client.packages().create(definition(16)).await?;
        let cache = &client.inner.wasix.dylink_cache;
        let run = async |package: crate::Package, custom: bool| -> crate::Result<i32> {
            let mut builder = client
                .sandboxes()
                .create()
                .package(package)
                .env("LD_LIBRARY_PATH", "/lib");
            if custom {
                builder = builder.extension_per_command(|scope: &mut CommandScope| {
                    scope.configure_engines("test", |_| Ok(()));
                    Custom
                });
            }
            let sandbox = builder.await?;
            let output = sandbox.command("main").output().await?;
            sandbox.close().await?;
            Ok(output.status.code())
        };
        assert_eq!(run(package.clone(), false).await?, 17);
        let cold = cache.stats();
        assert!(cold.entries >= 2);
        assert_eq!(run(package.clone(), false).await?, 17);
        let warm = cache.stats();
        assert!(warm.hits >= cold.hits + 2);
        assert_eq!(warm.misses, cold.misses);
        assert_eq!(run(package, true).await?, 17);
        assert_eq!(cache.stats(), warm);
        let changed = client.packages().create(definition(30)).await?;
        assert_eq!(run(changed, false).await?, 31);
        assert!(cache.stats().misses > warm.misses);
        assert_eq!(other.inner.wasix.dylink_cache.stats().entries, 0);
        other.shutdown().await?;
        client.shutdown().await
    }

    /// Loading a package lays nothing out. WASIX does when it meets the package, once,
    /// and a package built in memory has nothing to lay out.
    #[cfg(feature = "sys")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_package_keeps_the_layout_wasix_worked_out_for_it() -> crate::Result<()> {
        use std::sync::Arc;

        use super::layout;
        use crate::{CacheConfig, PackageSource, Wasmer, WasmerConfig};

        let state = tempfile::TempDir::new().unwrap();
        let client = Wasmer::with_config(WasmerConfig {
            cache: CacheConfig {
                root: state.path().to_owned(),
                ..Default::default()
            },
            ..WasmerConfig::default()
        })?;
        let module =
            wat::parse_str(r#"(module (memory (export "memory") 1) (func (export "_start")))"#)
                .unwrap();
        let fixture = tempfile::TempDir::new().unwrap();
        std::fs::write(
            fixture.path().join("wasmer.toml"),
            r#"
[package]
name = "test/layout"
version = "1.0.0"
description = "layout fixture"
[[module]]
name = "app"
source = "app.wasm"
abi = "wasi"
[[command]]
name = "app"
module = "app"
"#,
        )?;
        std::fs::write(fixture.path().join("app.wasm"), &module)?;
        let webc =
            wasmer_package::package::Package::from_manifest(fixture.path().join("wasmer.toml"))
                .unwrap()
                .serialize()
                .unwrap();

        let loaded = client.packages().load(PackageSource::webc(webc)).await?;
        assert!(loaded.inner.prepared.get().is_none());
        // A sandbox asks its runner as the package joins it.
        let sandbox = client.sandboxes().create().package(loaded.clone()).await?;
        assert!(loaded.inner.prepared.get().is_some());
        let first = layout(&loaded)?.expect("a loaded package has a layout");
        let second = layout(&loaded)?.expect("a loaded package has a layout");
        assert!(Arc::ptr_eq(&first, &second));

        let in_memory = sandbox
            .install_package(PackageSource::Bytes(module.into()))
            .await?;
        assert!(layout(&in_memory)?.is_none());
        assert!(in_memory.inner.prepared.get().is_none());
        sandbox.close().await?;
        client.shutdown().await
    }

    /// A sandbox refuses a package that WASIX cannot lay out as the package joins it, at
    /// creation and in `install_package`. This one maps a volume of a package that is not
    /// in its dependency tree.
    #[cfg(feature = "sys")]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_sandbox_refuses_a_package_wasix_cannot_lay_out() -> crate::Result<()> {
        use std::collections::{BTreeMap, HashMap};

        use wasmer_config::package::{PackageHash, PackageId};
        use wasmer_package::resolver::{ResolvedFileSystemMapping, ResolvedPackage};

        use crate::{
            CacheConfig, Error, Package, Wasmer, WasmerConfig,
            package::{PackageContainers, PackageData},
        };

        let state = tempfile::TempDir::new().unwrap();
        let client = Wasmer::with_config(WasmerConfig {
            cache: CacheConfig {
                root: state.path().to_owned(),
                ..Default::default()
            },
            ..WasmerConfig::default()
        })?;
        let id = PackageId::Hash(PackageHash::from_sha256_bytes([1; 32]));
        let absent = PackageId::Hash(PackageHash::from_sha256_bytes([2; 32]));
        let package = Package::from_binary(PackageData {
            id: id.clone(),
            commands: vec![],
            entrypoint_cmd: None,
            source: Some(PackageContainers {
                resolved: ResolvedPackage {
                    root_package: id,
                    commands: BTreeMap::new(),
                    entrypoint: None,
                    filesystem: vec![ResolvedFileSystemMapping {
                        mount_path: "/data".into(),
                        volume_name: "atom".to_owned(),
                        original_path: None,
                        package: absent,
                    }],
                },
                containers: HashMap::new(),
                local: false,
            }),
            root: None,
            host_mounts: vec![],
        });

        let created = client.sandboxes().create().package(package.clone()).await;
        assert!(matches!(created, Err(Error::PackageLoad { .. })));

        let sandbox = client.sandboxes().create().await?;
        let installed = sandbox.install_package(package.clone()).await;
        assert!(matches!(installed, Err(Error::PackageLoad { .. })));
        // Nothing was kept for it, so the next sandbox asks again.
        assert!(package.inner.prepared.get().is_none());
        sandbox.close().await?;
        client.shutdown().await
    }
}
