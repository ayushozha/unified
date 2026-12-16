//! A client on an injected `Runtime`, the way non-native embedders (such as the
//! JavaScript bindings) run the SDK. This one is built from native parts.
// The tests that run a program need a runner; their helpers go unused without one.
#![cfg_attr(not(feature = "wasix"), allow(dead_code, unused_imports))]

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use futures::future::BoxFuture;
use tempfile::TempDir;
use wasmer::Engine;
use wasmer_module_cache::{
    Artifact, ArtifactStore, CacheError, CacheKey, Layered, ModuleCache, Write,
};
use wasmer_package::http::{HttpClient, HttpRequest, HttpResponse};
use wasmer_sdk::{
    CacheConfig, EngineFactory, ExitReason, Result, Runtime, Stdio, Wasmer, WasmerConfig,
    runtime::Host,
};
use wasmer_types::Features;

const HELLO: &str = r#"(module
  (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 32) "hello")
  (func (export "_start")
    (i32.store (i32.const 0) (i32.const 32))
    (i32.store (i32.const 4) (i32.const 5))
    (drop (call $write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8)))))"#;

const SPIN: &str = r#"(module
  (memory (export "memory") 1)
  (func (export "_start") (loop (br 0))))"#;

/// Connects to port 80 of [`ELSEWHERE`] and exits with the errno of the call, or with 0.
const CONNECT: &str = r#"(module
  (import "wasixv2" "socket" (func $socket (param i32 i32 i32) (result i32)))
  (import "wasixv2" "connect" (func $connect (param i32 i32 i32) (result i32)))
  (import "wasixv2" "exit_group" (func $exit (param i32)))
  (memory (export "memory") 1)
  ;; sockaddr_in for 192.0.2.7:80
  (data (i32.const 16) "\02\00\00\50\c0\00\02\07\00\00\00\00\00\00\00\00")
  (func (export "_start")
    (call $exit
      (i32.sub
        (i32.const 0)
        (call $connect
          (call $socket (i32.const 2) (i32.const 1) (i32.const 0))
          (i32.const 16)
          (i32.const 16))))
    unreachable))"#;

#[derive(Debug)]
struct Offline;
impl HttpClient for Offline {
    fn request(&self, request: HttpRequest) -> BoxFuture<'_, anyhow::Result<HttpResponse>> {
        Box::pin(async move { anyhow::bail!("offline runtime: {}", request.url) })
    }
}

struct Injected {
    handle: tokio::runtime::Handle,
    cache: Arc<Layered>,
    /// The host networks it opens for its sandboxes. `None` opens none.
    networks: Option<Arc<HostNetworks>>,
}
impl Runtime for Injected {
    fn host(&self) -> Arc<dyn Host> {
        let host = wlk_host::TokioHost::default();
        match &self.networks {
            Some(networks) => Arc::new(Ahead {
                host,
                seconds: networks.ahead.clone(),
            }),
            None => Arc::new(host),
        }
    }
    fn spawn(&self, future: BoxFuture<'static, ()>) {
        self.handle.spawn(future);
    }
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        let _entered = self.handle.enter();
        Box::pin(tokio::time::sleep(duration))
    }
    fn engine(&self, features: &Features) -> anyhow::Result<Engine> {
        use wasmer::sys::{CompilerConfig as _, Cranelift, EngineBuilder};
        // The polls through which a kill ends a busy guest, as the SDK's own engines have.
        let mut config = Cranelift::default();
        config.enable_host_interrupts(true);
        Ok(EngineBuilder::new(config)
            .set_features(Some(features.clone()))
            .engine()
            .into())
    }
    fn module_cache(&self) -> Arc<dyn ModuleCache> {
        self.cache.clone()
    }
    fn http_client(&self) -> Arc<dyn HttpClient + Send + Sync> {
        Arc::new(Offline)
    }
    fn open_host_network(
        &self,
        closed: BoxFuture<'static, ()>,
    ) -> Option<Arc<dyn wlk_vnet::Backend>> {
        let network = Arc::new(HostNetwork::default());
        self.networks
            .as_ref()?
            .opened
            .lock()
            .unwrap()
            .push(network.clone());
        let ended = network.clone();
        self.handle.spawn(async move {
            closed.await;
            ended.closed.add_permits(1);
        });
        Some(network)
    }
}

/// The host networks a runtime opened, in the order its sandboxes asked.
#[derive(Default)]
struct HostNetworks {
    opened: Mutex<Vec<Arc<HostNetwork>>>,
    /// The seconds the runtime's monotonic clock is ahead of the host's.
    ahead: Arc<AtomicU64>,
}

/// The host, with a monotonic clock that a test moves ahead.
struct Ahead {
    host: wlk_host::TokioHost,
    seconds: Arc<AtomicU64>,
}

impl Host for Ahead {
    fn realtime(&self) -> Duration {
        self.host.realtime()
    }
    fn monotonic(&self) -> Duration {
        self.host.monotonic() + Duration::from_secs(self.seconds.load(Ordering::Relaxed))
    }
    fn sleep(&self, duration: Duration) -> wlk_host::LocalFuture<'_, ()> {
        self.host.sleep(duration)
    }
    fn thread_cpu_time(&self) -> Option<Duration> {
        self.host.thread_cpu_time()
    }
    fn thread_cpu_clock(&self) -> Option<Arc<dyn wlk_host::ThreadCpuClock>> {
        self.host.thread_cpu_clock()
    }
    fn random(&self, buf: &mut [u8]) {
        self.host.random(buf);
    }
    fn executor(&self) -> &dyn wlk_host::Executor {
        self.host.executor()
    }
    fn shared_pages(&self, size: u64) -> std::io::Result<Arc<dyn wlk_pages::SharedPages>> {
        self.host.shared_pages(size)
    }
}

/// An address no host has (RFC 5737).
const ELSEWHERE: std::net::Ipv4Addr = std::net::Ipv4Addr::new(192, 0, 2, 7);

/// One sandbox's host network. It answers every name with [`ELSEWHERE`] and refuses
/// every connection, and keeps what it was asked.
struct HostNetwork {
    asked: Mutex<Vec<String>>,
    /// Given a permit when the sandbox closed.
    closed: tokio::sync::Semaphore,
}

impl Default for HostNetwork {
    fn default() -> Self {
        Self {
            asked: Mutex::default(),
            closed: tokio::sync::Semaphore::new(0),
        }
    }
}

impl HostNetwork {
    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl wlk_vnet::Backend for HostNetwork {
    fn connect(
        &self,
        peer: std::net::SocketAddr,
        _: wlk_vnet::WaitQueue,
    ) -> std::result::Result<Arc<dyn wlk_vnet::BackendStream>, wlk_abi::Errno> {
        self.asked.lock().unwrap().push(format!("connect {peer}"));
        Err(wlk_abi::Errno::ECONNREFUSED)
    }
    fn datagram(
        &self,
        _: wlk_vnet::Domain,
        _: wlk_vnet::WaitQueue,
    ) -> std::result::Result<Arc<dyn wlk_vnet::BackendDatagram>, wlk_abi::Errno> {
        Err(wlk_abi::Errno::ENETUNREACH)
    }
    fn publish(
        &self,
        _: std::net::SocketAddr,
        _: u32,
        _: Arc<dyn wlk_vnet::InboundSink>,
    ) -> std::io::Result<Box<dyn wlk_vnet::Publication>> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn lookup(&self, lookup: wlk_vnet::Lookup, done: wlk_vnet::LookupDone) {
        let wlk_vnet::Lookup::Name(name) = lookup else {
            return done(Err(wlk_vnet::LookupError::Failed));
        };
        self.asked.lock().unwrap().push(format!("lookup {name}"));
        done(Ok(wlk_vnet::Found {
            answer: wlk_vnet::Answer::Addrs {
                canonical: name,
                addrs: vec![ELSEWHERE.into()],
            },
            ttl: 30,
        }));
    }
}

fn client() -> Result<Wasmer> {
    client_over(Layered::memory())
}

fn client_over(cache: Layered) -> Result<Wasmer> {
    Wasmer::with_runtime(
        WasmerConfig::default(),
        Arc::new(Injected {
            handle: tokio::runtime::Handle::current(),
            cache: Arc::new(cache),
            networks: None,
        }),
    )
}

/// Artifacts in memory, counting what is stored.
#[derive(Debug, Default)]
struct Artifacts {
    stored: Mutex<std::collections::HashMap<CacheKey, bytes::Bytes>>,
    puts: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl ArtifactStore for Artifacts {
    async fn get(
        &self,
        key: CacheKey,
        _: &Engine,
    ) -> std::result::Result<Option<Artifact>, CacheError> {
        let bytes = self.stored.lock().unwrap().get(&key).cloned();
        Ok(bytes.map(Artifact::Bytes))
    }
    async fn put(
        &self,
        key: CacheKey,
        _: &Engine,
        bytes: &bytes::Bytes,
    ) -> std::result::Result<(), CacheError> {
        self.puts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.stored.lock().unwrap().insert(key, bytes.clone());
        Ok(())
    }
    async fn contains(&self, key: CacheKey, _: &Engine) -> std::result::Result<bool, CacheError> {
        Ok(self.stored.lock().unwrap().contains_key(&key))
    }
    async fn remove(&self, key: CacheKey, _: &Engine) -> std::result::Result<(), CacheError> {
        self.stored.lock().unwrap().remove(&key);
        Ok(())
    }
}

#[cfg(feature = "wasix")]
#[tokio::test(flavor = "multi_thread")]
async fn an_artifact_store_keeps_what_runs_compile_once() -> Result<()> {
    let artifacts = Arc::new(Artifacts::default());
    let client = client_over(Layered::memory().with_store(artifacts.clone(), Write::Await))?;
    let package = client
        .packages()
        .load(wat::parse_str(HELLO).unwrap())
        .await?;
    let sandbox = client.sandboxes().create().package(package.clone()).await?;
    for _ in 0..2 {
        let output = sandbox.command(package.clone()).run().await?;
        assert_eq!(output.text()?, "hello");
    }
    assert_eq!(artifacts.puts.load(std::sync::atomic::Ordering::Relaxed), 1);
    sandbox.close().await?;
    client.shutdown().await
}

#[cfg(feature = "wasix")]
#[tokio::test(flavor = "multi_thread")]
#[cfg_attr(
    not(unix),
    ignore = "needs the engine to interrupt a busy guest: docs/architecture/execution.md#busy-guests"
)]
async fn injected_runtime_runs_commands_timeouts_and_closes() -> Result<()> {
    let client = client()?;
    let package = client
        .packages()
        .load(wat::parse_str(HELLO).unwrap())
        .await?;
    let sandbox = client.sandboxes().create().package(package.clone()).await?;
    for _ in 0..2 {
        assert_eq!(
            sandbox.command(package.clone()).run().await?.text()?,
            "hello"
        );
    }
    let spin = client
        .packages()
        .load(wat::parse_str(SPIN).unwrap())
        .await?;
    sandbox.install_package(spin.clone()).await?;
    let output = sandbox
        .command(spin.clone())
        .timeout(Duration::from_millis(50))
        .output()
        .await?;
    assert_eq!(output.reason, ExitReason::TimedOut);
    let mut process = sandbox.command(spin).stdout(Stdio::Null).spawn().await?;
    process.terminate(Duration::from_millis(20)).await?;
    assert_eq!(process.wait().await?.reason, ExitReason::Terminated);
    sandbox.close().await?;
    client.shutdown().await?;
    assert_eq!(
        client
            .packages()
            .load(wat::parse_str(HELLO).unwrap())
            .await
            .unwrap_err()
            .code(),
        "CLIENT_CLOSED"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn injected_runtime_reports_registry_failures_through_its_http_client() -> Result<()> {
    let client = client()?;
    let error = client.packages().load("wasmer/hello").await.unwrap_err();
    assert!(error.to_string().contains("offline runtime"), "{error}");
    assert!(
        matches!(error, wasmer_sdk::Error::PackageQuery { .. }),
        "{error:?}"
    );
    client.shutdown().await
}

#[test]
fn injected_runtime_rejects_an_engine_factory() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let error = Wasmer::with_runtime(
        WasmerConfig {
            engine: Some(EngineFactory::new(|_| anyhow::bail!("unused"))),
            ..WasmerConfig::default()
        },
        Arc::new(Injected {
            handle: runtime.handle().clone(),
            cache: Arc::new(Layered::memory()),
            networks: None,
        }),
    )
    .unwrap_err();
    assert_eq!(error.code(), "INVALID_ARGUMENT", "{error}");
}

/// The layers are built where a sandbox can have a backend for them to wrap.
#[cfg(all(feature = "wasix", any(unix, not(feature = "sys"))))]
#[tokio::test(flavor = "multi_thread")]
async fn injected_runtime_opens_the_host_network_of_each_sandbox_that_exits_at_the_host()
-> Result<()> {
    use wasmer_sdk::net::{Network, Policy};

    const DNS_REFUSED: i32 = 5;
    const EPERM: i32 = 1;
    const ECONNREFUSED: i32 = 111;
    let wait = Duration::from_secs(10);
    let networks = Arc::new(HostNetworks::default());
    let client = Wasmer::with_runtime(
        WasmerConfig::default(),
        Arc::new(Injected {
            handle: tokio::runtime::Handle::current(),
            cache: Arc::new(Layered::memory()),
            networks: Some(networks.clone()),
        }),
    )?;
    let opened = || networks.opened.lock().unwrap().clone();
    // Asks the sandbox's DNS server for `api.local` and posts to the address it is
    // answered with. It exits with the DNS answer's code, or with the errno of the call
    // that failed.
    let guest = wat::parse_str(include_str!("fixtures/http-post.wat")).unwrap();
    let guest = client.packages().load(guest).await?;
    let sandboxes = client.sandboxes();

    // The name and the connection both reach the network the runtime opened.
    let plain = sandboxes
        .create()
        .package(guest.clone())
        .network(Network::host())
        .await?;
    let output = plain.command(guest.clone()).output().await?;
    assert_eq!(output.status.code(), ECONNREFUSED);
    let [first] = &opened()[..] else {
        panic!("one sandbox, one host network");
    };
    assert_eq!(
        first.asked(),
        ["lookup api.local", &format!("connect {ELSEWHERE}:80")]
    );

    // Each sandbox has a network of its own, and its layers are around it: what a
    // policy refuses does not reach it.
    let policy = Policy::new().deny(["api.local"]);
    let denied = sandboxes
        .create()
        .package(guest.clone())
        .network(Network::host().policy(policy))
        .await?;
    let output = denied.command(guest.clone()).output().await?;
    assert_eq!(output.status.code(), DNS_REFUSED);
    let [_, second] = &opened()[..] else {
        panic!("two sandboxes, two host networks");
    };
    assert!(second.asked().is_empty(), "{:?}", second.asked());

    // A policy admits the address a name was answered with for a minute at least, and
    // the minute is counted on the clock of the runtime's host.
    let connect = client
        .packages()
        .load(wat::parse_str(CONNECT).unwrap())
        .await?;
    let named = sandboxes
        .create()
        .package(guest.clone())
        .package(connect.clone())
        .network(Network::host().policy(Policy::new().allow(["api.local"])))
        .await?;
    let third = opened().pop().unwrap();
    let connected = async || -> Result<i32> {
        Ok(named.command(connect.clone()).output().await?.status.code())
    };
    assert_eq!(
        connected().await?,
        EPERM,
        "an address no name was answered with"
    );
    let output = named.command(guest.clone()).output().await?;
    assert_eq!(output.status.code(), ECONNREFUSED);
    assert_eq!(connected().await?, ECONNREFUSED);
    networks.ahead.fetch_add(50, Ordering::Relaxed);
    assert_eq!(
        connected().await?,
        ECONNREFUSED,
        "50 seconds after the answer"
    );
    networks.ahead.fetch_add(10, Ordering::Relaxed);
    assert_eq!(connected().await?, EPERM, "60 seconds after the answer");
    let connects = format!("connect {ELSEWHERE}:80");
    assert_eq!(
        third.asked(),
        ["lookup api.local", &connects, &connects, &connects]
    );
    named.close().await?;

    // A sandbox that does not exit at the host opens none.
    let offline = sandboxes.create().network(Network::offline()).await?;
    offline.close().await?;
    assert_eq!(opened().len(), 3);

    // A network ends when its own sandbox closes.
    assert!(first.closed.try_acquire().is_err());
    plain.close().await?;
    drop(
        tokio::time::timeout(wait, first.closed.acquire())
            .await
            .expect("the first ended"),
    );
    assert!(second.closed.try_acquire().is_err());
    denied.close().await?;
    drop(
        tokio::time::timeout(wait, second.closed.acquire())
            .await
            .expect("the second ended"),
    );

    // And when its sandbox could not be created after all: this network publishes
    // nothing.
    let host = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
    let error = sandboxes
        .create()
        .network(Network::host())
        .publish(host, 80, wasmer_sdk::PortProtocol::Tcp)
        .await
        .expect_err("the port cannot be published");
    assert_eq!(error.code(), "INVALID_ARGUMENT", "{error}");
    let last = opened().pop().unwrap();
    assert_eq!(opened().len(), 4);
    drop(
        tokio::time::timeout(wait, last.closed.acquire())
            .await
            .expect("the last ended"),
    );
    client.shutdown().await
}

/// Catches its own exception: it uses a feature the default set leaves out, so it runs
/// only on an engine that enables the features its compiler supports besides.
const EXCEPTIONS: &str = r#"(module
  (tag $oops)
  (memory (export "memory") 1)
  (func (export "_start")
    (block $caught
      (try_table (catch_all $caught)
        (throw $oops)))))"#;

#[cfg(feature = "wasix")]
#[tokio::test(flavor = "multi_thread")]
async fn native_client_builds_engines_with_its_factory_once_per_feature_set() -> Result<()> {
    let state = TempDir::new().unwrap();
    let calls = Arc::new(Mutex::new(Vec::<Features>::new()));
    let factory = {
        let calls = calls.clone();
        EngineFactory::new(move |features| {
            calls.lock().unwrap().push(features.clone());
            Ok(cranelift(features))
        })
    };
    let client = Wasmer::with_config(WasmerConfig {
        cache: CacheConfig {
            root: state.path().into(),
            ..CacheConfig::default()
        },
        engine: Some(factory),
        ..WasmerConfig::default()
    })?;
    let hello = client
        .packages()
        .load(wat::parse_str(HELLO).unwrap())
        .await?;
    let exceptions = client
        .packages()
        .load(wat::parse_str(EXCEPTIONS).unwrap())
        .await?;
    let sandbox = client
        .sandboxes()
        .create()
        .package(hello.clone())
        .package(exceptions.clone())
        .await?;
    for _ in 0..2 {
        assert_eq!(sandbox.command(hello.clone()).run().await?.text()?, "hello");
    }
    assert!(sandbox.command(exceptions).run().await?.status.success());
    {
        let calls = calls.lock().unwrap();
        // Engines are kept per feature set for the client: three runs of modules whose
        // packages record no features, so one engine of the default features. Neither
        // module is validated to pick it.
        assert_eq!(*calls, [Features::default()]);
    }
    sandbox.close().await?;
    client.shutdown().await
}

#[cfg(feature = "wasix")]
#[tokio::test(flavor = "multi_thread")]
async fn engine_factory_errors_fail_the_run() -> Result<()> {
    let state = TempDir::new().unwrap();
    let client = Wasmer::with_config(WasmerConfig {
        cache: CacheConfig {
            root: state.path().into(),
            compiled_modules: false,
        },
        engine: Some(EngineFactory::new(|_| {
            anyhow::bail!("no backend supports these features")
        })),
        ..WasmerConfig::default()
    })?;
    let hello = client
        .packages()
        .load(wat::parse_str(HELLO).unwrap())
        .await?;
    let sandbox = client.sandboxes().create().package(hello.clone()).await?;
    let error = sandbox.command(hello).run().await.unwrap_err();
    assert!(
        format!("{error:#}").contains("no backend supports these features"),
        "{error:#}"
    );
    // With the disk cache off, nothing is compiled under the cache root.
    assert!(!state.path().join("cache-v1/compiled").exists());
    sandbox.close().await?;
    client.shutdown().await
}

/// A Cranelift engine with `features` and every feature Cranelift supports besides, as
/// [`Runtime::engine`] asks.
fn cranelift(features: &Features) -> Engine {
    use wasmer::sys::{CompilerConfig as _, Cranelift, EngineBuilder, Target};
    let config = Cranelift::default();
    let mut enabled = config.supported_features_for_target(&Target::default());
    enabled.extend(features);
    EngineBuilder::new(config)
        .set_features(Some(enabled))
        .engine()
        .into()
}
