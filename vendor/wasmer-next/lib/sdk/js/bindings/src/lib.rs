//! The Web Worker runtime for `wasmer-sdk`, and its JavaScript API.
//!
//! The Rust SDK knows nothing about browsers or Node.js: this crate gives it a
//! [`runtime::WorkerRuntime`] (workers, timers, the JavaScript engine, `fetch` and
//! caches) through `Wasmer::with_runtime`.
#![cfg(target_arch = "wasm32")]
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::missing_errors_doc,
    clippy::missing_fields_in_debug,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::type_complexity
)]

mod gui;
mod host_globals;
mod http_client;
mod module_cache;
mod network_functions;
mod node_network;
mod package_cache;
mod package_progress;
mod runtime;
mod task_manager;
mod tasks;
mod wisp;
mod worker_utils;

use std::{
    collections::BTreeMap,
    future::IntoFuture,
    net::SocketAddr,
    rc::Rc,
    sync::{Arc, Mutex as StdMutex},
    time::Duration,
};

use js_sys::Uint8Array;
use network_functions::{Calls, Functions, Kept, NetworkFunctions};
use node_network::{NodeNetwork, NodeNetworkBridge, Prepared, Transport};
use once_cell::sync::Lazy;
use package_cache::{HostPackageCache, NodeCacheBridge};
use serde::Deserialize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, ReadHalf, WriteHalf},
    sync::{Mutex, Notify},
};
use wasm_bindgen::prelude::*;
use wasmer_package::{loader::PackageCache, resolver::QueryCache};
use wasmer_sdk::{
    AutoPublish, Command, Output, Package, PackageSource, PortProtocol, Process, ProcessHandle,
    ProcessStderr, ProcessStdin, ProcessStdout, Sandbox, SandboxBuilder, Stdio, TerminalOptions,
    Wasmer, WasmerConfig,
    net::{Body, GuestStream, Network, Policy, Request, Sniff},
};

pub use tasks::ThreadPoolWorker;

pub(crate) static CUSTOM_WORKER_URL: Lazy<StdMutex<Option<String>>> = Lazy::new(StdMutex::default);
pub(crate) static CUSTOM_SDK_URL: Lazy<StdMutex<Option<String>>> = Lazy::new(StdMutex::default);

#[wasm_bindgen(start)]
fn initialize() {
    console_error_panic_hook::set_once();
    // A syscall of a guest that cannot suspend (beneath a JavaScript frame, as an N-API
    // callback runs it) blocks its worker instead of failing: it waits for another thread, as
    // on Linux. A guest that can suspend still does, and only a worker can block.
    wlk_host::set_thread_blocking(
        || {
            thread_local! {
                static WORKER: bool = matches!(
                    worker_utils::GlobalScope::current(),
                    worker_utils::GlobalScope::Worker(_)
                );
            }
            wasmer::js::guest_cannot_suspend() && WORKER.with(|worker| *worker)
        },
        || std::time::Duration::from_secs_f64(runtime::high_resolution_now() / 1000.0),
        |waited| {
            web_sys::console::warn_1(&JsValue::from_str(&format!(
                "a guest that cannot suspend (beneath a JavaScript frame) has blocked its worker \
                 for {} s in a syscall: what is to wake it may need this worker's event loop",
                waited.as_secs()
            )));
        },
    );
}

/// Hash program bytes without depending on a host Worker `SubtleCrypto` API.
#[wasm_bindgen(js_name = hashBrowserModule)]
pub fn hash_browser_module(bytes: &[u8]) -> String {
    wasmer_types::ModuleHash::sha256(bytes)
        .to_string()
        .to_ascii_lowercase()
}

#[wasm_bindgen(js_name = setSDKUrl)]
pub fn set_sdk_url(url: String) {
    *CUSTOM_SDK_URL.lock().expect("SDK URL lock poisoned") = Some(url);
}

#[wasm_bindgen(js_name = setWorkerUrl)]
pub fn set_worker_url(url: String) {
    *CUSTOM_WORKER_URL.lock().expect("worker URL lock poisoned") = Some(url);
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientOptions {
    output_bytes: Option<f64>,
    parallelism: Option<f64>,
    worker_per_thread: Option<bool>,
    guest_memory_gc_budget: Option<f64>,
    cache: Option<ClientCacheOptions>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientCacheOptions {
    mode: Option<String>,
    namespace: Option<String>,
    read_only: Option<bool>,
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const MAX_WASM32_SIZE: u64 = u32::MAX as u64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PackageDefinition {
    modules: BTreeMap<String, serde_bytes::ByteBuf>,
    commands: BTreeMap<String, PackageCommandDefinition>,
    entrypoint: Option<String>,
    #[serde(default)]
    files: BTreeMap<String, serde_bytes::ByteBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PackageCommandDefinition {
    module: String,
}

impl From<PackageDefinition> for wasmer_sdk::PackageDefinition {
    fn from(value: PackageDefinition) -> Self {
        Self {
            modules: value
                .modules
                .into_iter()
                .map(|(name, bytes)| (name, bytes.into_vec().into()))
                .collect(),
            commands: value
                .commands
                .into_iter()
                .map(|(name, command)| {
                    (
                        name,
                        wasmer_sdk::PackageCommandDefinition {
                            module: command.module,
                        },
                    )
                })
                .collect(),
            entrypoint: value.entrypoint,
            files: value
                .files
                .into_iter()
                .map(|(path, bytes)| (path, bytes.into_vec().into()))
                .collect(),
        }
    }
}

/// A sandbox's network, as the `host`, `offline`, `policy` and `routes` functions of the
/// JavaScript package describe it: an exit, and the layers around it, innermost first.
/// A JavaScript function is described by its number in the sandbox's
/// [`NetworkFunctions`].
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NetworkDescription {
    exit: String,
    #[serde(default)]
    layers: Vec<NetworkLayer>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum NetworkLayer {
    /// Without `allow`, what `deny` does not match goes through, or to the functions.
    #[serde(rename_all = "camelCase")]
    Policy {
        allow: Option<Vec<String>>,
        #[serde(default)]
        deny: Vec<String>,
        /// The function asked about each DNS question the lists leave open.
        resolve: Option<u32>,
        /// The function asked about each connection the lists leave open.
        connect: Option<u32>,
        /// How long a function may take: 10 seconds when not given.
        timeout_ms: Option<f64>,
        /// The ports whose connections `connect` is asked about with the host name the
        /// guest writes first: 443 and 80 when not given, and none when empty.
        sniff: Option<Vec<(u16, Sniffed)>>,
    },
    /// Pairs of a host and what answers it.
    Routes { routes: Vec<(String, RouteTarget)> },
}

/// What a guest's first bytes on a port are read as.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Sniffed {
    Tls,
    Http,
}

/// What answers a route: the URL its requests are sent on to, or a function.
#[derive(Deserialize)]
#[serde(untagged)]
enum RouteTarget {
    Url(String),
    Function(u32),
}

impl NetworkDescription {
    /// The SDK's network of this description, whose functions are called through `calls`.
    fn network(self, calls: Option<&Arc<Calls>>) -> Result<Network, JsValue> {
        let mut network = match self.exit.as_str() {
            "host" => Network::host(),
            "offline" => Network::offline(),
            other => {
                return Err(custom_error(
                    "CAPABILITY_UNAVAILABLE",
                    &format!("unsupported network exit `{other}`"),
                ));
            }
        };
        let calls = || {
            calls.cloned().ok_or_else(|| {
                custom_error(
                    "INVALID_ARGUMENT",
                    "the network has a function, and its functions were not given",
                )
            })
        };
        for layer in self.layers {
            network = match layer {
                NetworkLayer::Policy {
                    allow,
                    deny,
                    resolve,
                    connect,
                    timeout_ms,
                    sniff,
                } => {
                    let mut policy = Policy::new().deny(deny);
                    if let Some(allow) = allow {
                        policy = policy.allow(allow);
                    }
                    // A JavaScript function runs on the thread that created the sandbox,
                    // so each is one that answers later: the kernel never waits for it.
                    if let Some(function) = resolve {
                        let calls = calls()?;
                        policy = policy.on_resolve_async(move |question| {
                            calls.clone().resolve(function, question)
                        });
                    }
                    if let Some(function) = connect {
                        let calls = calls()?;
                        policy = policy.on_connect_async(move |connection| {
                            calls.clone().connect(function, connection)
                        });
                    }
                    if let Some(timeout) = timeout_ms {
                        let timeout = Duration::try_from_secs_f64(timeout / 1000.0)
                            .ok()
                            .filter(|timeout| !timeout.is_zero())
                            .ok_or_else(|| {
                                custom_error(
                                    "INVALID_ARGUMENT",
                                    "`timeoutMs` is a number of milliseconds above zero",
                                )
                            })?;
                        policy = policy.timeout(timeout);
                    }
                    if let Some(ports) = sniff {
                        policy = policy.sniff(ports.into_iter().map(|(port, protocol)| {
                            let protocol = match protocol {
                                Sniffed::Tls => Sniff::Tls,
                                Sniffed::Http => Sniff::Http,
                            };
                            (port, protocol)
                        }));
                    }
                    network.policy(policy)
                }
                NetworkLayer::Routes { routes } => {
                    let mut routed = network;
                    for (host, target) in routes {
                        routed = match target {
                            RouteTarget::Url(url) => routed.route(host, url),
                            RouteTarget::Function(function) => {
                                let calls = calls()?;
                                routed.route_fn(host, move |request| {
                                    calls.clone().request(function, request)
                                })
                            }
                        };
                    }
                    routed
                }
            };
        }
        Ok(network)
    }
}

#[wasm_bindgen(js_name = WasmerCore)]
pub struct JsWasmer {
    inner: Wasmer,
    tasks: Arc<tasks::ThreadPool>,
    /// The task that serves the sandboxes' host networks, in Node.js.
    host_network: Option<node_network::Serving>,
    /// What asks that task to bind a sandbox's published ports.
    network: Option<NodeNetwork>,
    /// The JavaScript functions of the sandboxes' networks, and the task that calls them.
    functions: Rc<Functions>,
    calling: node_network::Serving,
}

#[wasm_bindgen(js_class = WasmerCore)]
impl JsWasmer {
    #[wasm_bindgen(js_name = create)]
    /// `node_network` is the Node entry point's bridge to `node:net` and `node:dns`, which
    /// carries the sandboxes whose network exits at `host()`. Call this on the thread
    /// that made the bridge.
    pub fn create(
        options: JsValue,
        node_network: Option<NodeNetworkBridge>,
        node_cache: Option<NodeCacheBridge>,
    ) -> Result<Self, JsValue> {
        let options: ClientOptions = if options.is_null() || options.is_undefined() {
            ClientOptions::default()
        } else {
            serde_wasm_bindgen::from_value(options).map_err(js_error)?
        };
        // Validated for compatibility; the pool starts workers on demand.
        if let Some(value) = options.parallelism {
            validate_usize("parallelism", value, 1)?;
        }
        let tasks = Arc::new(tasks::ThreadPool::new(tasks::PoolOptions {
            worker_per_thread: options.worker_per_thread.unwrap_or(false),
            guest_memory_gc_budget: options
                .guest_memory_gc_budget
                .map(|bytes| validate_usize("guestMemoryGcBudget", bytes, 0))
                .transpose()?
                .map_or(tasks::DEFAULT_GUEST_MEMORY_GC_BUDGET, |bytes| bytes as u64),
        }));
        let config = WasmerConfig {
            output_bytes: options
                .output_bytes
                .map(|bytes| validate_usize("outputBytes", bytes, 0))
                .transpose()?
                .unwrap_or(16 * 1024 * 1024),
            ..WasmerConfig::default()
        };
        let cache = match options
            .cache
            .as_ref()
            .and_then(|cache| cache.mode.as_deref())
        {
            Some("disabled" | "memory") => None,
            Some("node") => {
                let bridge = node_cache.as_ref().ok_or_else(|| {
                    custom_error(
                        "INITIALIZATION_ERROR",
                        "the Node package cache bridge was not provided",
                    )
                })?;
                Some(Arc::new(HostPackageCache::node(bridge)))
            }
            Some("browser") | None => Some(Arc::new(HostPackageCache::browser(
                options
                    .cache
                    .as_ref()
                    .and_then(|cache| cache.namespace.as_deref()),
                options
                    .cache
                    .as_ref()
                    .and_then(|cache| cache.read_only)
                    .unwrap_or(false),
            ))),
            Some(other) => {
                return Err(custom_error(
                    "INVALID_ARGUMENT",
                    &format!("unsupported cache mode `{other}`"),
                ));
            }
        };
        let query_cache = cache.clone().map(|cache| -> Arc<dyn QueryCache> { cache });
        let package_cache = cache.map(|cache| -> Arc<dyn PackageCache> { cache });
        let (network, host_network) = node_network.map(NodeNetwork::start).unzip();
        let runtime = runtime::WorkerRuntime::new(
            Arc::clone(&tasks),
            query_cache,
            package_cache,
            network.clone(),
        );
        let inner = Wasmer::with_runtime(config, Arc::new(runtime)).map_err(sdk_error)?;
        let (functions, calling) = Functions::start();
        Ok(Self {
            inner,
            tasks,
            host_network,
            network,
            functions: Rc::new(functions),
            calling,
        })
    }

    #[wasm_bindgen(js_name = createPackage)]
    pub async fn create_package(&self, definition: JsValue) -> Result<JsPackage, JsValue> {
        let definition: PackageDefinition = serde_wasm_bindgen::from_value(definition)
            .map_err(|error| custom_error("INVALID_ARGUMENT", &error.to_string()))?;
        self.inner
            .packages()
            .create(definition.into())
            .await
            .map(|inner| JsPackage { inner })
            .map_err(sdk_error)
    }

    #[wasm_bindgen(js_name = loadPackage)]
    pub async fn load_package(&self, specifier: String) -> Result<JsPackage, JsValue> {
        self.inner
            .packages()
            .load(specifier)
            .await
            .map(|inner| JsPackage { inner })
            .map_err(sdk_error)
    }

    #[wasm_bindgen(js_name = loadPackageBytes)]
    pub async fn load_package_bytes(&self, bytes: Uint8Array) -> Result<JsPackage, JsValue> {
        self.inner
            .packages()
            .load(PackageSource::bytes(bytes.to_vec()))
            .await
            .map(|inner| JsPackage { inner })
            .map_err(sdk_error)
    }

    #[wasm_bindgen(js_name = sandbox)]
    pub fn sandbox(&self) -> JsSandboxBuilder {
        JsSandboxBuilder {
            inner: Some(self.inner.sandboxes().create()),
            tasks: Arc::clone(&self.tasks),
            functions: Rc::clone(&self.functions),
            kept: None,
            wisp: None,
            host: self.network.clone(),
            exits_at_host: false,
            published: Vec::new(),
            webgpu: None,
            gui: None,
            napi: false,
        }
    }

    pub async fn shutdown(&self) -> Result<(), JsValue> {
        let closed = self.inner.shutdown().await.map_err(sdk_error);
        // After the sandboxes, whose connections it carries, and whatever became of them:
        // the bridge is closed next.
        if let Some(host_network) = &self.host_network {
            host_network.end().await;
        }
        // The sandboxes ask their functions nothing more. A call that still waits is
        // cancelled, and the thread lets go of every sandbox's functions.
        self.calling.end().await;
        closed?;
        self.tasks
            .close_and_wait()
            .await
            .map_err(|error| custom_error("WORKER_FAILED", &error.to_string()))?;
        Ok(())
    }
}

#[wasm_bindgen(js_name = PackageCore)]
pub struct JsPackage {
    inner: Package,
}

#[wasm_bindgen(js_class = PackageCore)]
impl JsPackage {
    #[wasm_bindgen(getter)]
    pub fn id(&self) -> String {
        self.inner.id()
    }

    #[wasm_bindgen(getter)]
    pub fn commands(&self) -> Vec<String> {
        self.inner.commands()
    }

    #[wasm_bindgen(getter)]
    pub fn entrypoint(&self) -> Option<String> {
        self.inner.entrypoint()
    }

    #[wasm_bindgen(js_name = hasCommand)]
    pub fn has_command(&self, name: String) -> bool {
        self.inner.command(name).is_ok()
    }
}

#[wasm_bindgen(js_name = SandboxBuilderCore)]
pub struct JsSandboxBuilder {
    inner: Option<SandboxBuilder>,
    tasks: Arc<tasks::ThreadPool>,
    functions: Rc<Functions>,
    /// The JavaScript functions of the sandbox's network, when it has some.
    kept: Option<Kept>,
    wisp: Option<wisp::Prepared>,
    /// What binds the sandbox's published ports, in Node.js.
    host: Option<NodeNetwork>,
    /// Whether the sandbox's network exits at `host()`.
    exits_at_host: bool,
    /// The host addresses the sandbox publishes, and the guest port of each.
    published: Vec<(Transport, SocketAddr, u16)>,
    /// Each command gets a WebGPU context of its own, made from these in
    /// `start`, where they learn the GUI's waker.
    webgpu: Option<WebGpuSettings>,
    gui: Option<wasmer_gui::GuiCtx>,
    napi: bool,
}

/// A sandbox's WebGPU grant, as `webgpu` validated it.
struct WebGpuSettings {
    limits: wasmer_webgpu::WebGpuLimits,
    force_fallback_adapter: bool,
    canvas_scope: u32,
}

/// What `webgpu` takes from the JavaScript facade.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WebGpuOptions {
    canvas_scope: u32,
    force_fallback_adapter: Option<bool>,
    max_devices: Option<f64>,
    max_objects: Option<f64>,
    max_gpu_memory_bytes: Option<f64>,
}

#[wasm_bindgen(js_class = SandboxBuilderCore)]
impl JsSandboxBuilder {
    pub fn package(&mut self, package: &JsPackage) -> Result<(), JsValue> {
        let builder = self.take()?.package(package.inner.clone());
        self.inner = Some(builder);
        Ok(())
    }

    pub fn file(&mut self, path: String, bytes: Uint8Array) -> Result<(), JsValue> {
        let builder = self.take()?.file(path, bytes.to_vec());
        self.inner = Some(builder);
        Ok(())
    }

    pub fn env(&mut self, key: String, value: String) -> Result<(), JsValue> {
        let builder = self.take()?.env(key, value);
        self.inner = Some(builder);
        Ok(())
    }

    /// Configure guest networking from a network's description. A sandbox that is given
    /// none has no network. A pattern or a route that cannot be read fails `start`.
    ///
    /// `functions` holds the JavaScript functions the description names by number, and
    /// is called on this thread. It is let go of when the sandbox closes, when its
    /// creation fails, and when the client closes.
    pub fn network(
        &mut self,
        description: JsValue,
        functions: Option<NetworkFunctions>,
    ) -> Result<(), JsValue> {
        let description: NetworkDescription = serde_wasm_bindgen::from_value(description)
            .map_err(|error| custom_error("INVALID_ARGUMENT", &error.to_string()))?;
        let (calls, kept) = functions
            .map(|functions| self.functions.of(functions))
            .unzip();
        let exits_at_host = description.exit == "host";
        let network = description.network(calls.as_ref())?;
        self.wisp = None;
        self.kept = kept;
        self.exits_at_host = exits_at_host;
        let builder = self.take()?.network(network);
        self.inner = Some(builder);
        Ok(())
    }

    /// Forward connections to the host address `host` (datagrams, with `udp`) to the
    /// guest port `guest_port`. The address is bound when the sandbox starts and let go
    /// of when it closes, and one that is taken fails `start`.
    pub fn publish(&mut self, host: String, guest_port: f64, udp: bool) -> Result<(), JsValue> {
        let address: SocketAddr = host.parse().map_err(|_| {
            let message =
                format!("`publish`: `{host}` is not a host address, as in `127.0.0.1:8080`");
            custom_error("INVALID_ARGUMENT", &message)
        })?;
        let guest_port = validate_integer("publish", guest_port, 1, u64::from(u16::MAX))? as u16;
        let (transport, protocol) = if udp {
            (Transport::Udp, PortProtocol::Udp)
        } else {
            (Transport::Tcp, PortProtocol::Tcp)
        };
        let builder = self.take()?.publish(address, guest_port, protocol);
        self.inner = Some(builder);
        self.published.push((transport, address, guest_port));
        Ok(())
    }

    /// Publish the guest's listeners on the host as they listen: `"off"`, on the host's
    /// `"loopback"`, or at the `"same"` address the guest bound.
    #[wasm_bindgen(js_name = autoPublish)]
    pub fn auto_publish(&mut self, mode: String) -> Result<(), JsValue> {
        let mode = match mode.as_str() {
            "off" => AutoPublish::Off,
            "loopback" => AutoPublish::Loopback,
            "same" => AutoPublish::SameAddress,
            _ => {
                let message = "`autoPublish` must be 'off', 'same' or 'loopback'";
                return Err(custom_error("INVALID_ARGUMENT", message));
            }
        };
        let builder = self.take()?.auto_publish(mode);
        self.inner = Some(builder);
        Ok(())
    }

    /// Host directory mounts are not available in this release.
    #[wasm_bindgen(js_name = mountHost)]
    pub fn mount_host(
        &mut self,
        _path: String,
        _mount_id: u32,
        _read_only: bool,
    ) -> Result<(), JsValue> {
        Err(unavailable("host directory mounts"))
    }

    /// Host-backed workspaces are not available in this release.
    #[wasm_bindgen(js_name = storageHost)]
    pub fn storage_host(&mut self, _mount_id: u32) -> Result<(), JsValue> {
        Err(unavailable("host-backed workspaces"))
    }

    /// The page owns the WISP connection for this sandbox only.
    #[wasm_bindgen(js_name = networkWisp)]
    pub fn network_wisp(&mut self, bridge: wisp::Bridge) -> Result<(), JsValue> {
        if self.host.is_some() {
            return Err(unavailable("WISP networking in Node.js"));
        }
        self.inner = Some(self.take()?.network(Network::host()));
        self.kept = None;
        self.wisp = Some(wisp::Prepared {
            bridge,
            loopback: false,
        });
        Ok(())
    }

    #[wasm_bindgen(js_name = allowLoopbackEgress)]
    pub fn allow_loopback_egress(&mut self) -> Result<(), JsValue> {
        let wisp = self
            .wisp
            .as_mut()
            .ok_or_else(|| custom_error("INVALID_ARGUMENT", "loopback egress requires WISP"))?;
        wisp.loopback = true;
        Ok(())
    }

    #[wasm_bindgen(js_name = restrictNetworkPeers)]
    pub fn restrict_network_peers(&self) -> Result<(), JsValue> {
        Err(unavailable("network peers"))
    }

    #[wasm_bindgen(js_name = addNetworkPeer)]
    pub fn add_network_peer(&self, _peer: &JsSandbox) -> Result<(), JsValue> {
        Err(unavailable("network peers"))
    }

    /// Grant guests WebGPU: programs built against `webgpu.h` then run on the
    /// browser's GPU. The JavaScript facade owns the canvases a guest may
    /// present to and names them with `canvasScope`.
    pub fn webgpu(&mut self, options: JsValue) -> Result<(), JsValue> {
        let options: WebGpuOptions = serde_wasm_bindgen::from_value(options)
            .map_err(|error| custom_error("INVALID_ARGUMENT", &error.to_string()))?;
        let limits = wasmer_webgpu::WebGpuLimits {
            max_devices: options
                .max_devices
                .map(|value| validate_usize("webgpu.limits.maxDevices", value, 1))
                .transpose()?,
            max_objects: options
                .max_objects
                .map(|value| validate_usize("webgpu.limits.maxObjects", value, 1))
                .transpose()?,
            max_gpu_memory_bytes: options
                .max_gpu_memory_bytes
                .map(|value| {
                    validate_integer(
                        "webgpu.limits.maxGpuMemoryBytes",
                        value,
                        0,
                        MAX_SAFE_INTEGER,
                    )
                })
                .transpose()?,
            ..wasmer_webgpu::WebGpuLimits::default()
        };
        if self.inner.is_none() {
            return Err(consumed());
        }
        self.webgpu = Some(WebGpuSettings {
            limits,
            force_fallback_adapter: options.force_fallback_adapter.unwrap_or(false),
            canvas_scope: options.canvas_scope,
        });
        Ok(())
    }

    /// Grant guests windows and input: programs built against
    /// `<wasmer/gui.h>` then get canvases of the page as their windows.
    /// `settings` is plain data (what guests may do, and how much); `page`
    /// holds the functions with which the JavaScript facade finds the
    /// canvases. Call it on the page's thread.
    pub fn gui(&mut self, settings: JsValue, page: JsValue) -> Result<(), JsValue> {
        if self.inner.is_none() {
            return Err(consumed());
        }
        self.gui = Some(gui::context(settings, &page)?);
        Ok(())
    }

    /// Grant guests N-API (`napi` and `napi_extension_wasmer_v0`), served by
    /// the JavaScript engine of the worker each command runs in.
    pub fn napi(&mut self) -> Result<(), JsValue> {
        if self.inner.is_none() {
            return Err(consumed());
        }
        self.napi = true;
        Ok(())
    }

    /// A scope selects the page's media host. No scope explicitly grants disabled media.
    pub fn media(&mut self, scope: Option<u32>) -> Result<(), JsValue> {
        let builder = self.take()?;
        self.inner = Some(match scope {
            Some(scope) => {
                builder.extension(wasmer_media::browser::BrowserMediaExtension::new(scope))
            }
            None => builder.extension(wasmer_media::MediaExtension::new(Arc::new(
                wasmer_media::runtime::Disabled,
            ))),
        });
        Ok(())
    }

    pub async fn start(mut self) -> Result<JsSandbox, JsValue> {
        let mut builder = self.take()?;
        // WebGPU wakes a guest waiting for GUI events, as in the CLI.
        let waker = self.gui.as_ref().map(wasmer_gui::GuiCtx::event_waker);
        // Each command gets a GUI scope and a WebGPU context of its own, which
        // killing it closes: that is what ends a wait for input or for the
        // GPU, which the kill signal does not reach. The kill hook holds the
        // scope, which closes when the command is done with it.
        if let Some(gui) = self.gui.take() {
            builder = builder.extension_per_command(move |command| {
                let scope = gui.scope();
                let extension = scope.extension();
                command.on_kill(move || scope.close());
                extension
            });
        }
        if let Some(settings) = self.webgpu.take() {
            builder = builder.extension_per_command(move |command| {
                let mut context = wasmer_webgpu::WebGpuCtx::builder()
                    .limits(settings.limits.clone())
                    .force_fallback_adapter(settings.force_fallback_adapter)
                    .canvas_scope(settings.canvas_scope);
                if let Some(wake) = &waker {
                    context = context.event_waker(Arc::clone(wake));
                }
                let context = context.build();
                let control = context.runtime_control();
                command.on_kill(move || control.terminate_all());
                context.extension()
            });
        }
        if self.napi {
            builder = builder.extension_per_command(|scope| {
                wasmer_napi::NapiExtension::for_command(wasmer_napi::NapiCtx::default(), scope)
            });
        }
        // Around another exit the SDK refuses a published port, and says why.
        let host = self.host.filter(|_| self.exits_at_host);
        let host = host.map(|host| {
            let prepared = host.prepare();
            (host, prepared)
        });
        let created = match &host {
            Some((host, prepared)) => {
                // The host binds each address now, so that one it cannot have fails here.
                for (transport, address, guest_port) in self.published {
                    if let Err(error) = host.bind(prepared, transport, address).await {
                        host.release(prepared).await;
                        let message =
                            format!("cannot publish {address} to guest port {guest_port}: {error}");
                        return Err(custom_error("INVALID_ARGUMENT", &message));
                    }
                }
                let created = node_network::creating(prepared.clone(), builder.into_future()).await;
                if created.is_err() {
                    host.release(prepared).await;
                }
                created
            }
            None => wisp::creating(self.wisp, builder.into_future()).await,
        };
        created
            .map(|inner| JsSandbox {
                inner,
                tasks: self.tasks,
                functions: self.kept,
                host,
            })
            .map_err(sdk_error)
    }
}

impl JsSandboxBuilder {
    fn take(&mut self) -> Result<SandboxBuilder, JsValue> {
        self.inner
            .take()
            .ok_or_else(|| custom_error("TARGET_ERROR", "sandbox builder was already consumed"))
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct JsFileStat {
    kind: &'static str,
    size: f64,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct JsDirEntry {
    name: String,
    kind: &'static str,
    size: f64,
}

fn stat_parts(metadata: &wasmer_sdk::FileMetadata) -> (&'static str, f64) {
    let kind = match metadata.file_type {
        wasmer_sdk::FileType::Directory => "directory",
        wasmer_sdk::FileType::File => "file",
    };
    #[allow(clippy::cast_precision_loss)]
    (kind, metadata.len as f64)
}

#[wasm_bindgen(js_name = SandboxCore)]
pub struct JsSandbox {
    inner: Sandbox,
    /// The SDK's synchronous filesystem calls wait for its service worker, so they
    /// run on a pool worker: the main thread must keep driving the pool.
    tasks: Arc<tasks::ThreadPool>,
    /// The JavaScript functions of the sandbox's network, when it has some.
    functions: Option<Kept>,
    /// What holds the listeners and UDP sockets of the sandbox's host network, in Node.js.
    host: Option<(NodeNetwork, Arc<Prepared>)>,
}

impl JsSandbox {
    async fn off_main_thread<T: Send + 'static>(
        &self,
        work: impl FnOnce(wasmer_sdk::SandboxFileSystem) -> wasmer_sdk::Result<T> + Send + 'static,
    ) -> Result<T, JsValue> {
        let fs = self.inner.fs().clone();
        let executor: &dyn wlk_host::Executor = &*self.tasks;
        executor
            .run_blocking(move || work(fs))
            .await
            .map_err(sdk_error)
    }
}

#[wasm_bindgen(js_class = SandboxCore)]
impl JsSandbox {
    pub fn command(&self, name: String) -> JsCommand {
        JsCommand {
            inner: Some(self.inner.command(name)),
        }
    }

    #[wasm_bindgen(js_name = commandPackage)]
    pub fn command_package(&self, package: &JsPackage) -> JsCommand {
        JsCommand {
            inner: Some(self.inner.command(package.inner.clone())),
        }
    }

    /// A command explicitly qualified by its package, resolving name
    /// collisions between installed packages.
    #[wasm_bindgen(js_name = commandRef)]
    pub fn command_ref(&self, package: &JsPackage, name: String) -> Result<JsCommand, JsValue> {
        let reference = package.inner.command(name).map_err(sdk_error)?;
        Ok(JsCommand {
            inner: Some(self.inner.command(reference)),
        })
    }

    #[wasm_bindgen(js_name = installPackage)]
    pub async fn install_package(&self, specifier: String) -> Result<JsPackage, JsValue> {
        self.inner
            .install_package(specifier)
            .await
            .map(|inner| JsPackage { inner })
            .map_err(sdk_error)
    }

    #[wasm_bindgen(js_name = installPackageBytes)]
    pub async fn install_package_bytes(&self, bytes: Uint8Array) -> Result<JsPackage, JsValue> {
        self.inner
            .install_package(PackageSource::bytes(bytes.to_vec()))
            .await
            .map(|inner| JsPackage { inner })
            .map_err(sdk_error)
    }

    #[wasm_bindgen(js_name = installPackageRef)]
    pub async fn install_package_ref(&self, package: &JsPackage) -> Result<JsPackage, JsValue> {
        self.inner
            .install_package(package.inner.clone())
            .await
            .map(|inner| JsPackage { inner })
            .map_err(sdk_error)
    }

    #[wasm_bindgen(js_name = writeFile)]
    pub async fn write_file(&self, path: String, bytes: Uint8Array) -> Result<(), JsValue> {
        self.inner
            .fs()
            .write(path, bytes.to_vec())
            .await
            .map_err(sdk_error)
    }

    #[wasm_bindgen(js_name = readFile)]
    pub async fn read_file(&self, path: String) -> Result<Uint8Array, JsValue> {
        self.inner
            .fs()
            .read(path)
            .await
            .map(|bytes| Uint8Array::from(bytes.as_slice()))
            .map_err(sdk_error)
    }

    pub async fn mkdir(&self, path: String, recursive: bool) -> Result<(), JsValue> {
        self.off_main_thread(move |fs| {
            if recursive {
                fs.create_dir_all(path)
            } else {
                fs.create_dir(path)
            }
        })
        .await
    }

    #[wasm_bindgen(js_name = readDir)]
    pub async fn read_dir(&self, path: String) -> Result<JsValue, JsValue> {
        let entries: Vec<JsDirEntry> = self
            .off_main_thread(move |fs| fs.read_dir(path))
            .await?
            .into_iter()
            .map(|entry| {
                let (kind, size) = stat_parts(&entry.metadata);
                JsDirEntry {
                    name: entry.name,
                    kind,
                    size,
                }
            })
            .collect();
        serde_wasm_bindgen::to_value(&entries).map_err(js_error)
    }

    pub async fn stat(&self, path: String) -> Result<JsValue, JsValue> {
        let metadata = self.off_main_thread(move |fs| fs.stat(path)).await?;
        let (kind, size) = stat_parts(&metadata);
        serde_wasm_bindgen::to_value(&JsFileStat { kind, size }).map_err(js_error)
    }

    pub async fn remove(&self, path: String, recursive: bool) -> Result<(), JsValue> {
        self.off_main_thread(move |fs| fs.remove(path, recursive))
            .await
    }

    pub async fn rename(&self, from: String, to: String) -> Result<(), JsValue> {
        self.inner.fs().rename(from, to).await.map_err(sdk_error)
    }

    /// Wait until a guest TCP listener accepts connections on `port`.
    #[wasm_bindgen(js_name = waitForPort)]
    pub async fn wait_for_port(&self, port: f64, timeout_ms: f64) -> Result<(), JsValue> {
        let port = validate_integer("port", port, 1, u64::from(u16::MAX))? as u16;
        let timeout = validate_duration("timeoutMs", timeout_ms)?;
        self.inner
            .ports()
            .wait(port, timeout)
            .await
            .map_err(sdk_error)
    }

    /// Connects to the TCP server a guest program listens with on `port`.
    pub async fn connect(&self, port: f64) -> Result<JsGuestStream, JsValue> {
        let port = validate_integer("port", port, 1, u64::from(u16::MAX))? as u16;
        let stream = self.inner.connect(port).await.map_err(sdk_error)?;
        let (reader, writer) = tokio::io::split(stream);
        Ok(JsGuestStream {
            reader: Mutex::new(Some(reader)),
            writer: Mutex::new(Some(writer)),
            closed: Closed::default(),
        })
    }

    /// Sends one HTTP request to a guest's server. `headers` are `[name, value]` pairs,
    /// `body` is a `Uint8Array` or nothing, and `aborted` is a promise that settles when
    /// the caller no longer waits for the response's head. The caller settles it after
    /// this call too, whatever came of it: a `JsFuture` keeps its closures until its
    /// promise settles.
    pub async fn fetch(
        &self,
        method: String,
        url: String,
        headers: js_sys::Array,
        body: JsValue,
        aborted: js_sys::Promise,
    ) -> Result<JsFetched, JsValue> {
        let invalid = |message: String| custom_error("INVALID_ARGUMENT", &message);
        let mut request = Request::new(match body.dyn_ref::<Uint8Array>() {
            Some(bytes) => Body::from(bytes.to_vec()),
            None => Body::empty(),
        });
        *request.method_mut() = http::Method::from_bytes(method.as_bytes())
            .map_err(|_| invalid(format!("`fetch`: `{method}` is not an HTTP method")))?;
        *request.uri_mut() = url
            .parse()
            .map_err(|_| invalid(format!("`fetch`: `{url}` is not a URL")))?;
        for header in headers.iter() {
            let header = js_sys::Array::from(&header);
            let name = header.get(0).as_string().unwrap_or_default();
            // A header's value in JavaScript is a byte string.
            let value: Option<Vec<u8>> = header
                .get(1)
                .as_string()
                .unwrap_or_default()
                .chars()
                .map(|byte| u8::try_from(u32::from(byte)).ok())
                .collect();
            let value = value
                .and_then(|value| http::HeaderValue::from_bytes(&value).ok())
                .ok_or_else(|| invalid(format!("`fetch`: `{name}` has a value no header holds")))?;
            let name = http::HeaderName::try_from(name.as_str())
                .map_err(|_| invalid(format!("`fetch`: `{name}` is not a header's name")))?;
            request.headers_mut().append(name, value);
        }
        let answered = std::pin::pin!(self.inner.fetch(request));
        let aborted = wasm_bindgen_futures::JsFuture::from(aborted);
        // Dropping the request's future closes its connection.
        let response = match futures::future::select(answered, aborted).await {
            futures::future::Either::Left((response, _)) => response.map_err(sdk_error)?,
            futures::future::Either::Right(_) => {
                return Err(custom_error("CANCELLED", "the request was aborted"));
            }
        };
        let (head, body) = response.into_parts();
        Ok(JsFetched {
            status: head.status.as_u16(),
            headers: head
                .headers
                .iter()
                .map(|(name, value)| {
                    let value = network_functions::byte_string(value.as_bytes());
                    js_sys::Array::of2(&name.as_str().into(), &value.into())
                })
                .collect(),
            body: Mutex::new(Some(body)),
            closed: Closed::default(),
        })
    }

    /// Browser HTTP ingress is not available in this release: no ports listen.
    #[wasm_bindgen(js_name = isHttpPortListening)]
    pub fn is_http_port_listening(&self, _port: f64) -> Result<bool, JsValue> {
        Err(unavailable("browser HTTP ingress"))
    }

    pub async fn close(&self) -> Result<(), JsValue> {
        let closed = self.inner.close().await.map_err(sdk_error);
        if let Some(functions) = &self.functions {
            functions.release();
        }
        // The host has the sandbox's published addresses free again when this returns.
        if let Some((host, prepared)) = &self.host {
            host.release(prepared).await;
        }
        closed
    }

    /// `None`: this sandbox has no browser HTTP ingress.
    #[wasm_bindgen(js_name = httpListeningPorts)]
    pub fn http_listening_ports(&self) -> Result<Option<Vec<u16>>, JsValue> {
        Ok(None)
    }

    #[wasm_bindgen(js_name = connectTcp)]
    pub fn connect_tcp(&self, _port: f64) -> Result<JsValue, JsValue> {
        Err(unavailable("browser TCP connections"))
    }

    #[wasm_bindgen(js_name = handleHttpRequest)]
    pub async fn handle_http_request(
        &self,
        _port: f64,
        _method: String,
        _path: String,
        _headers: JsValue,
        _body: Uint8Array,
    ) -> Result<JsValue, JsValue> {
        Err(unavailable("browser HTTP ingress"))
    }
}

#[wasm_bindgen(js_name = CommandCore)]
pub struct JsCommand {
    inner: Option<Command>,
}

#[wasm_bindgen(js_class = CommandCore)]
impl JsCommand {
    pub fn args(&mut self, args: Vec<String>) -> Result<(), JsValue> {
        self.inner_mut()?.args(args);
        Ok(())
    }

    pub fn env(&mut self, key: String, value: String) -> Result<(), JsValue> {
        self.inner_mut()?.env(key, value);
        Ok(())
    }

    #[wasm_bindgen(js_name = currentDir)]
    pub fn current_dir(&mut self, path: String) -> Result<(), JsValue> {
        self.inner_mut()?.current_dir(path);
        Ok(())
    }

    pub fn input(&mut self, bytes: Uint8Array) -> Result<(), JsValue> {
        self.inner_mut()?.input(bytes.to_vec());
        Ok(())
    }

    #[wasm_bindgen(js_name = outputBytes)]
    pub fn output_bytes(&mut self, bytes: f64) -> Result<(), JsValue> {
        let bytes = validate_usize("outputBytes", bytes, 0)?;
        self.inner_mut()?.output_bytes(bytes);
        Ok(())
    }

    #[wasm_bindgen(js_name = timeoutMs)]
    pub fn timeout_ms(&mut self, milliseconds: f64) -> Result<(), JsValue> {
        let timeout = validate_duration("timeoutMs", milliseconds)?;
        self.inner_mut()?.timeout(timeout);
        Ok(())
    }

    /// Attach an interactive terminal with the given character dimensions.
    pub fn terminal(&mut self, columns: f64, rows: f64) -> Result<(), JsValue> {
        let columns = validate_integer("terminal.columns", columns, 1, u64::from(u32::MAX))?;
        let rows = validate_integer("terminal.rows", rows, 1, u64::from(u32::MAX))?;
        self.inner_mut()?
            .terminal(TerminalOptions::new(columns as u32, rows as u32));
        Ok(())
    }

    /// Live stdin mode for `spawn()`: `"pipe"` or `"closed"`.
    #[wasm_bindgen(js_name = stdinMode)]
    pub fn stdin_mode(&mut self, mode: String) -> Result<(), JsValue> {
        let stdio = match mode.as_str() {
            "pipe" => Stdio::Piped,
            "closed" => Stdio::Null,
            other => return Err(invalid_stdio_mode(other)),
        };
        self.inner_mut()?.stdin(stdio);
        Ok(())
    }

    /// Live stdout mode for `spawn()`: `"pipe"`, `"capture"`, or `"discard"`.
    #[wasm_bindgen(js_name = stdoutMode)]
    pub fn stdout_mode(&mut self, mode: String) -> Result<(), JsValue> {
        let stdio = parse_output_mode(&mode)?;
        self.inner_mut()?.stdout(stdio);
        Ok(())
    }

    /// Live stderr mode for `spawn()`: `"pipe"`, `"capture"`, or `"discard"`.
    #[wasm_bindgen(js_name = stderrMode)]
    pub fn stderr_mode(&mut self, mode: String) -> Result<(), JsValue> {
        let stdio = parse_output_mode(&mode)?;
        self.inner_mut()?.stderr(stdio);
        Ok(())
    }

    pub async fn run(mut self) -> Result<JsOutput, JsValue> {
        self.take()?
            .output()
            .await
            .map(|inner| JsOutput { inner })
            .map_err(sdk_error)
    }

    pub async fn spawn(mut self) -> Result<JsProcess, JsValue> {
        let mut process = self.take()?.spawn().await.map_err(sdk_error)?;
        let handle = process.handle();
        let stdin = process.take_stdin();
        let stdout = process.take_stdout();
        let stderr = process.take_stderr();
        Ok(JsProcess {
            id: process.id(),
            handle,
            process: Mutex::new(process),
            stdin: Mutex::new(stdin),
            stdout: Mutex::new(stdout),
            stderr: Mutex::new(stderr),
        })
    }
}

fn parse_output_mode(mode: &str) -> Result<Stdio, JsValue> {
    match mode {
        "pipe" => Ok(Stdio::Piped),
        "capture" => Ok(Stdio::Capture),
        "discard" => Ok(Stdio::Null),
        other => Err(invalid_stdio_mode(other)),
    }
}

fn invalid_stdio_mode(mode: &str) -> JsValue {
    custom_error("TARGET_ERROR", &format!("unsupported stdio mode `{mode}`"))
}

impl JsCommand {
    fn inner_mut(&mut self) -> Result<&mut Command, JsValue> {
        self.inner
            .as_mut()
            .ok_or_else(|| custom_error("TARGET_ERROR", "command was already consumed"))
    }

    fn take(&mut self) -> Result<Command, JsValue> {
        self.inner
            .take()
            .ok_or_else(|| custom_error("TARGET_ERROR", "command was already consumed"))
    }
}

#[wasm_bindgen(js_name = OutputCore)]
pub struct JsOutput {
    inner: Output,
}

#[wasm_bindgen(js_class = OutputCore)]
impl JsOutput {
    #[wasm_bindgen(getter, js_name = exitCode)]
    pub fn exit_code(&self) -> i32 {
        self.inner.status.code()
    }

    #[wasm_bindgen(getter)]
    pub fn ok(&self) -> bool {
        self.inner.ok()
    }

    /// Why the process stopped: `"exited"`, `"terminated"`, or `"timeout"`.
    #[wasm_bindgen(getter)]
    pub fn reason(&self) -> String {
        self.inner.reason.as_str().to_owned()
    }

    #[wasm_bindgen(getter)]
    pub fn stdout(&self) -> Uint8Array {
        Uint8Array::from(self.inner.stdout.bytes())
    }

    #[wasm_bindgen(getter)]
    pub fn stderr(&self) -> Uint8Array {
        Uint8Array::from(self.inner.stderr.bytes())
    }

    #[wasm_bindgen(getter, js_name = stdoutTruncated)]
    pub fn stdout_truncated(&self) -> bool {
        self.inner.stdout.truncated()
    }

    #[wasm_bindgen(getter, js_name = stderrTruncated)]
    pub fn stderr_truncated(&self) -> bool {
        self.inner.stderr.truncated()
    }
}

#[wasm_bindgen(js_name = ProcessCore)]
pub struct JsProcess {
    id: u32,
    /// Signals never contend with a concurrent `wait()`: they go through the
    /// lock-free handle, not the mutex that `wait()` holds.
    handle: ProcessHandle,
    process: Mutex<Process>,
    stdin: Mutex<Option<ProcessStdin>>,
    stdout: Mutex<Option<ProcessStdout>>,
    stderr: Mutex<Option<ProcessStderr>>,
}

#[wasm_bindgen(js_class = ProcessCore)]
impl JsProcess {
    #[wasm_bindgen(getter)]
    pub fn id(&self) -> u32 {
        self.id
    }

    #[wasm_bindgen(js_name = writeStdin)]
    pub async fn write_stdin(&self, bytes: Uint8Array) -> Result<(), JsValue> {
        let mut stdin = self.stdin.lock().await;
        stdin
            .as_mut()
            .ok_or_else(|| custom_error("TARGET_ERROR", "stdin is closed"))?
            .write_all(&bytes.to_vec())
            .await
            .map_err(js_error)
    }

    #[wasm_bindgen(js_name = closeStdin)]
    pub async fn close_stdin(&self) -> Result<(), JsValue> {
        let mut stdin = self.stdin.lock().await.take();
        if let Some(stdin) = stdin.as_mut() {
            stdin.shutdown().await.map_err(js_error)?;
        }
        Ok(())
    }

    #[wasm_bindgen(js_name = readStdout)]
    pub async fn read_stdout(&self, max_bytes: f64) -> Result<JsValue, JsValue> {
        let max_bytes = validate_usize("maxBytes", max_bytes, 1)?;
        read_stream(&self.stdout, max_bytes).await
    }

    #[wasm_bindgen(js_name = readStderr)]
    pub async fn read_stderr(&self, max_bytes: f64) -> Result<JsValue, JsValue> {
        let max_bytes = validate_usize("maxBytes", max_bytes, 1)?;
        read_stream(&self.stderr, max_bytes).await
    }

    pub async fn wait(&self) -> Result<JsOutput, JsValue> {
        self.process
            .lock()
            .await
            .wait()
            .await
            .map(|inner| JsOutput { inner })
            .map_err(sdk_error)
    }

    pub async fn terminate(&self, grace_ms: f64) -> Result<(), JsValue> {
        let grace = validate_duration("gracePeriodMs", grace_ms)?;
        self.handle.terminate(grace).await;
        Ok(())
    }

    pub fn kill(&self) {
        self.handle.kill();
    }

    #[wasm_bindgen(js_name = resizeTerminal)]
    pub fn resize_terminal(&self, columns: f64, rows: f64) -> Result<(), JsValue> {
        let columns = validate_integer("terminal.columns", columns, 1, u64::from(u32::MAX))?;
        let rows = validate_integer("terminal.rows", rows, 1, u64::from(u32::MAX))?;
        self.handle
            .resize_terminal(columns as u32, rows as u32)
            .map_err(sdk_error)
    }
}

/// Tells the calls that wait on a stream that it was closed from JavaScript, so that a
/// read or a write the guest never answers does not keep the stream.
#[derive(Default)]
struct Closed {
    closed: std::sync::atomic::AtomicBool,
    told: Notify,
}

impl Closed {
    fn close(&self) {
        self.closed
            .store(true, std::sync::atomic::Ordering::Release);
        self.told.notify_waiters();
    }

    /// Runs `work` until the stream is closed: `None` then.
    async fn until<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut told = std::pin::pin!(self.told.notified());
        // Waiting before the look, so a close between the two is not missed.
        told.as_mut().enable();
        if self.closed.load(std::sync::atomic::Ordering::Acquire) {
            return None;
        }
        match futures::future::select(std::pin::pin!(work), told).await {
            futures::future::Either::Left((done, _)) => Some(done),
            futures::future::Either::Right(_) => None,
        }
    }
}

/// The host's end of a connection to a guest program's server.
#[wasm_bindgen(js_name = GuestStreamCore)]
pub struct JsGuestStream {
    reader: Mutex<Option<ReadHalf<GuestStream>>>,
    writer: Mutex<Option<WriteHalf<GuestStream>>>,
    closed: Closed,
}

#[wasm_bindgen(js_class = GuestStreamCore)]
impl JsGuestStream {
    /// What the guest wrote next, `maxBytes` at most. `null` at the end of what it
    /// writes, and once the stream is closed.
    pub async fn read(&self, max_bytes: f64) -> Result<JsValue, JsValue> {
        let max_bytes = validate_usize("maxBytes", max_bytes, 1)?;
        match self
            .closed
            .until(read_stream(&self.reader, max_bytes))
            .await
        {
            Some(read) => read,
            None => Ok(JsValue::NULL),
        }
    }

    pub async fn write(&self, bytes: Uint8Array) -> Result<(), JsValue> {
        let bytes = bytes.to_vec();
        let closed = || custom_error("TARGET_ERROR", "the connection is closed");
        let written = self.closed.until(async {
            let mut writer = self.writer.lock().await;
            let writer = writer.as_mut().ok_or_else(closed)?;
            writer.write_all(&bytes).await.map_err(js_error)
        });
        written.await.unwrap_or_else(|| Err(closed()))
    }

    /// Ends what the host writes: the guest reads the end of it, and can still answer.
    #[wasm_bindgen(js_name = closeWrite)]
    pub async fn close_write(&self) -> Result<(), JsValue> {
        let ended = self.closed.until(async {
            let mut writer = self.writer.lock().await.take();
            match writer.as_mut() {
                Some(writer) => writer.shutdown().await.map_err(js_error),
                None => Ok(()),
            }
        });
        ended.await.unwrap_or(Ok(()))
    }

    /// Closes the connection, whatever waits on it.
    pub async fn close(&self) {
        self.closed.close();
        drop(self.reader.lock().await.take());
        drop(self.writer.lock().await.take());
    }
}

/// A guest server's response to [`JsSandbox::fetch`]: its head, and its body as it is
/// read off the connection.
#[wasm_bindgen(js_name = FetchedCore)]
pub struct JsFetched {
    status: u16,
    headers: js_sys::Array,
    body: Mutex<Option<Body>>,
    closed: Closed,
}

#[wasm_bindgen(js_class = FetchedCore)]
impl JsFetched {
    #[wasm_bindgen(getter)]
    pub fn status(&self) -> u16 {
        self.status
    }

    /// The headers as `[name, value]` pairs, one for each value of a name.
    #[wasm_bindgen(getter)]
    pub fn headers(&self) -> js_sys::Array {
        self.headers.clone()
    }

    /// The body's next bytes. `null` at its end, and once the body was cancelled.
    pub async fn read(&self) -> Result<JsValue, JsValue> {
        let next = self.closed.until(async {
            let mut body = self.body.lock().await;
            let Some(reading) = body.as_mut() else {
                return Ok(JsValue::NULL);
            };
            match futures::StreamExt::next(reading).await {
                Some(Ok(bytes)) => Ok(Uint8Array::from(&bytes[..]).into()),
                Some(Err(error)) => {
                    body.take();
                    Err(sdk_error(error))
                }
                // The end of the body lets go of the connection.
                None => {
                    body.take();
                    Ok(JsValue::NULL)
                }
            }
        });
        next.await.unwrap_or(Ok(JsValue::NULL))
    }

    /// Drops the body, and the connection with it.
    pub async fn cancel(&self) {
        self.closed.close();
        drop(self.body.lock().await.take());
    }
}

async fn read_stream<S>(stream: &Mutex<Option<S>>, max_bytes: usize) -> Result<JsValue, JsValue>
where
    S: tokio::io::AsyncRead + Unpin,
{
    let mut stream = stream.lock().await;
    let Some(reader) = stream.as_mut() else {
        return Ok(JsValue::NULL);
    };
    let mut bytes = vec![0_u8; max_bytes.max(1)];
    let length = reader.read(&mut bytes).await.map_err(js_error)?;
    if length == 0 {
        stream.take();
        return Ok(JsValue::NULL);
    }
    bytes.truncate(length);
    Ok(Uint8Array::from(bytes.as_slice()).into())
}

/// Convert an SDK error into a JavaScript error carrying its provisional code.
fn sdk_error(error: wasmer_sdk::Error) -> JsValue {
    custom_error(error.code(), &error.to_string())
}

fn consumed() -> JsValue {
    custom_error("TARGET_ERROR", "sandbox builder was already consumed")
}

/// A JavaScript error with the SDK name and a machine-readable code.
/// A phase-2 capability (networking, host filesystems) this build lacks.
fn unavailable(capability: &str) -> JsValue {
    custom_error(
        "CAPABILITY_UNAVAILABLE",
        &format!("{capability} is not available in this build of the SDK"),
    )
}

fn custom_error(code: &str, message: &str) -> JsValue {
    let error = js_sys::Error::new(message);
    error.set_name("WasmerError");
    let _ = js_sys::Reflect::set(&error, &JsValue::from_str("code"), &JsValue::from_str(code));
    error.into()
}

/// Fallback for non-SDK failures (stream I/O, serialization).
fn js_error(error: impl std::fmt::Display) -> JsValue {
    custom_error("TARGET_ERROR", &error.to_string())
}

fn validate_duration(name: &str, value: f64) -> Result<Duration, JsValue> {
    validate_integer(name, value, 0, MAX_SAFE_INTEGER).map(Duration::from_millis)
}

fn validate_usize(name: &str, value: f64, minimum: u64) -> Result<usize, JsValue> {
    let value = validate_integer(name, value, minimum, MAX_WASM32_SIZE)?;
    usize::try_from(value).map_err(|_| invalid_numeric_argument(name, minimum, MAX_WASM32_SIZE))
}

fn validate_integer(name: &str, value: f64, minimum: u64, maximum: u64) -> Result<u64, JsValue> {
    #[allow(clippy::cast_precision_loss)]
    let minimum_f64 = minimum as f64;
    #[allow(clippy::cast_precision_loss)]
    let maximum_f64 = maximum as f64;
    if !value.is_finite() || value.fract() != 0.0 || value < minimum_f64 || value > maximum_f64 {
        return Err(invalid_numeric_argument(name, minimum, maximum));
    }
    Ok(value as u64)
}

fn invalid_numeric_argument(name: &str, minimum: u64, maximum: u64) -> JsValue {
    custom_error(
        "INVALID_ARGUMENT",
        &format!("`{name}` must be an integer between {minimum} and {maximum}, inclusive"),
    )
}
