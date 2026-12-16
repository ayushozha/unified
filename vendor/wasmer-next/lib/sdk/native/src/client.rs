use crate::package_progress::{Progress, SharedPackageLoader, observe};
use crate::runtime::{EngineFactory, ModuleObserver, ModuleValidator, Runtime};
use crate::{
    Error, Package, PackageDefinition, PackageLoadOptions, PackageSource, Result, SandboxBuilder,
    sandbox::SandboxInner, service::Services,
};
#[cfg(feature = "sys")]
use sha2::Digest;
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    str::FromStr,
    sync::{
        Arc, Mutex, RwLock, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use wasmer::Engine;
use wasmer_config::package::{PackageHash, PackageId, PackageSource as WasmerPackageSource};
use wasmer_package::http::HttpClient;
#[cfg(feature = "sys")]
use wasmer_package::http::reqwest::ReqwestHttpClient;
use wasmer_package::{
    loader::{LoadedPackage, PackageDownloader, fetch_dependencies},
    resolver::{BackendSource, MultiSource, PackageInfo, QueryError, Resolution, Source, resolve},
};
use webc::Container;

const REGISTRY_QUERY_CACHE_TTL: Duration = Duration::from_mins(10);

/// Persistent cache configuration.
#[derive(Clone, Debug)]
pub struct CacheConfig {
    pub root: PathBuf,
    /// Keep compiled modules on disk under `root`. `false` keeps them in memory for
    /// the client's lifetime.
    pub compiled_modules: bool,
}
impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            root: PathBuf::from(".wasmer"),
            compiled_modules: true,
        }
    }
}
/// Where packages named by registry specifier or URL come from.
#[derive(Clone, Debug, Default)]
pub struct RegistryConfig {
    /// The registry's GraphQL endpoint. `None` is Wasmer's production registry.
    pub endpoint: Option<String>,
    /// Sent to `endpoint` as its auth token, and used for downloads from
    /// `endpoint`'s host unless `download_tokens` names that host.
    pub token: Option<String>,
    /// Download credentials by URL authority (`host[:port]`), for the hosts that
    /// serve package archives.
    pub download_tokens: BTreeMap<String, String>,
    /// Packages that win over the registry: a `.webc` file, or a directory laid out
    /// `<namespace>/<name>/<version>.webc` and queried on demand. Native clients only.
    pub local_packages: Vec<PathBuf>,
    /// Resolve only from `local_packages` and loaded packages: no registry query and
    /// no URL download.
    pub offline: bool,
}
/// Client-wide SDK configuration.
#[derive(Clone, Debug)]
pub struct WasmerConfig {
    pub cache: CacheConfig,
    /// Maximum bytes retained from each captured output stream.
    pub output_bytes: usize,
    pub registry: RegistryConfig,
    /// Builds the engines of [`Wasmer::new`] and [`Wasmer::with_config`] clients.
    /// `None` is Cranelift (V8 on Windows). [`Wasmer::with_runtime`] rejects it: the
    /// runtime supplies the engines.
    pub engine: Option<EngineFactory>,
    /// Checks each program a run starts, for any client.
    pub validate_module: Option<ModuleValidator>,
    /// Observes the modules runs load or compile, for any client.
    pub module_progress: Option<ModuleObserver>,
}
impl Default for WasmerConfig {
    fn default() -> Self {
        Self {
            cache: CacheConfig::default(),
            output_bytes: 16 * 1024 * 1024,
            registry: RegistryConfig::default(),
            engine: None,
            validate_module: None,
            module_progress: None,
        }
    }
}
/// Shared entry point for package and sandbox services.
#[derive(Clone)]
pub struct Wasmer {
    pub(crate) inner: Arc<ClientInner>,
}
/// Package acquisition operations for one [`Wasmer`] client.
#[derive(Clone, Debug)]
pub struct Packages {
    client: Wasmer,
}
/// Sandbox creation operations for one [`Wasmer`] client.
#[derive(Clone, Debug)]
pub struct Sandboxes {
    client: Wasmer,
}
pub(crate) struct ClientInner {
    pub(crate) runtime: Arc<dyn Runtime>,
    pub(crate) services: Services,
    #[cfg_attr(not(feature = "wasix"), allow(dead_code))]
    pub(crate) engine: Engine,
    /// What the WASIX runner keeps for the client: its compiler, engines and compiled
    /// modules.
    #[cfg(feature = "wasix")]
    pub(crate) wasix: crate::wasix::compiler::ClientState,
    pub(crate) output_bytes: usize,
    pub(crate) validate_module: Option<ModuleValidator>,
    #[cfg_attr(not(feature = "wasix"), allow(dead_code))]
    pub(crate) module_progress: Option<ModuleObserver>,
    pub(crate) sandboxes: Mutex<Vec<Weak<SandboxInner>>>,
    source: Arc<dyn Source + Send + Sync>,
    registry_packages: RwLock<HashMap<String, Package>>,
    loader: Arc<SharedPackageLoader>,
    closed: AtomicBool,
    close_started: AtomicBool,
    close_result: tokio::sync::watch::Sender<Option<std::result::Result<(), String>>>,
}
impl std::fmt::Debug for Wasmer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Wasmer")
            .field("closed", &self.inner.closed.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}
impl Wasmer {
    /// A native client with the default configuration.
    #[cfg(feature = "sys")]
    pub fn new() -> Result<Self> {
        Self::with_config(WasmerConfig::default())
    }
    /// A native client: tokio, Cranelift, and caches under `config.cache.root`.
    #[cfg(feature = "sys")]
    pub fn with_config(config: WasmerConfig) -> Result<Self> {
        let services = Services::new()?;
        let handle = services.handle();
        let http_client = {
            let _entered = handle.enter();
            Arc::new(ReqwestHttpClient::default())
        };
        Self::assemble(config, http_client, services)
    }
    /// A client on an embedder's `runtime`, which supplies the host, engines, downloads
    /// and caches. `config.cache` is unused: caches come from the runtime.
    ///
    /// # Errors
    ///
    /// Fails if `config.engine` is set (the runtime supplies engines), if
    /// `config.registry` names local packages (they need the host filesystem), or if
    /// the registry endpoint is not a URL.
    pub fn with_runtime(config: WasmerConfig, runtime: Arc<dyn Runtime>) -> Result<Self> {
        if config.engine.is_some() {
            return Err(Error::InvalidArgument {
                message: "`WasmerConfig::engine` is for native clients; a client on a \
                          `Runtime` gets its engines from `Runtime::engine`"
                    .into(),
            });
        }
        if !config.registry.local_packages.is_empty() {
            return Err(Error::CapabilityUnavailable {
                capability: "local packages need a native client's host filesystem",
            });
        }
        let http_client = runtime.http_client();
        let mut source = MultiSource::new();
        let mut downloader = PackageDownloader::new(http_client.clone());
        if !config.registry.offline {
            let mut backend = registry_backend(&config.registry, &http_client)?;
            downloader = downloader.with_tokens(download_tokens(&config.registry, &backend));
            if let Some(cache) = runtime.query_cache() {
                backend = backend.with_query_cache(cache, REGISTRY_QUERY_CACHE_TTL);
            }
            source.add_source(backend);
        }
        if let Some(cache) = runtime.package_cache() {
            downloader = downloader.with_cache(cache);
        }
        let services = Services::with_runtime(runtime.clone())?;
        Ok(Self::from_parts(
            config, runtime, services, source, downloader, None,
        ))
    }
    #[cfg(all(test, feature = "sys"))]
    fn new_with_http_client(
        config: WasmerConfig,
        http_client: Arc<dyn HttpClient + Send + Sync>,
    ) -> Result<Self> {
        Self::assemble(config, http_client, Services::new()?)
    }
    #[cfg(feature = "sys")]
    fn assemble(
        config: WasmerConfig,
        http_client: Arc<dyn HttpClient + Send + Sync>,
        services: Services,
    ) -> Result<Self> {
        use wasmer_package::resolver::{InMemorySource, LocalRegistrySource, WebSource};

        let root = absolutize(config.cache.root.clone())?;
        let package_cache = root.join("cache-v1/packages");
        // Artifacts below this sit in one folder per engine `deterministic_id`, so
        // engines of different backends share it safely. The `cranelift` name predates
        // `WasmerConfig::engine` and stays, so existing caches remain valid.
        let compiled_cache = config
            .cache
            .compiled_modules
            .then(|| root.join("cache-v1/compiled").join(target_identity()));
        let mut source = MultiSource::new();
        let mut downloader = PackageDownloader::new(http_client.clone());
        // Local packages go first, so they win over the registry, as the ones given to
        // `wasmer run --use` do: a directory is queried on demand like a registry, a file
        // is loaded now.
        let mut preloaded = InMemorySource::new();
        for path in &config.registry.local_packages {
            let local_package = |error: &dyn std::fmt::Display| Error::Initialization {
                message: format!("unable to load local package `{}`: {error}", path.display()),
            };
            if path.is_dir() {
                let local =
                    LocalRegistrySource::new(path).map_err(|error| local_package(&error))?;
                source.add_source(local);
            } else {
                preloaded
                    .add_webc(path)
                    .map_err(|error| local_package(&error))?;
            }
        }
        source.add_source(preloaded);
        let mut directories = vec![package_cache.clone()];
        directories.extend(compiled_cache.clone());
        if !config.registry.offline {
            let backend = registry_backend(&config.registry, &http_client)?;
            downloader = downloader.with_tokens(download_tokens(&config.registry, &backend));
            let registry_cache = registry_cache_dir(&root, &backend);
            let downloads = root.join("cache-v1/downloads");
            source.add_source(
                backend.with_local_cache(registry_cache.clone(), REGISTRY_QUERY_CACHE_TTL),
            );
            source.add_source(WebSource::new(downloads.clone(), http_client.clone()));
            directories.extend([registry_cache, downloads]);
        }
        for directory in &directories {
            std::fs::create_dir_all(directory).map_err(|error| Error::Initialization {
                message: format!(
                    "unable to create cache directory `{}`: {error}",
                    directory.display()
                ),
            })?;
        }
        let runtime: Arc<dyn Runtime> = Arc::new(crate::runtime::NativeRuntime::new(
            services.handle(),
            http_client,
            compiled_cache.as_deref(),
            config.engine.clone(),
        ));
        let downloader = downloader.with_cache_dir(package_cache);
        Ok(Self::from_parts(
            config,
            runtime,
            services,
            source,
            downloader,
            compiled_cache,
        ))
    }
    fn from_parts(
        config: WasmerConfig,
        runtime: Arc<dyn Runtime>,
        services: Services,
        source: MultiSource,
        downloader: PackageDownloader,
        compiled_cache: Option<PathBuf>,
    ) -> Self {
        #[cfg(feature = "wasix")]
        let wasix = crate::wasix::compiler::ClientState::new(
            &runtime,
            services.host(),
            config.module_progress.clone(),
            compiled_cache,
        );
        #[cfg(not(feature = "wasix"))]
        drop(compiled_cache);
        Self {
            inner: Arc::new(ClientInner {
                runtime,
                services,
                engine: Engine::default(),
                #[cfg(feature = "wasix")]
                wasix,
                output_bytes: config.output_bytes,
                validate_module: config.validate_module,
                module_progress: config.module_progress,
                sandboxes: Mutex::default(),
                source: Arc::new(source),
                loader: Arc::new(SharedPackageLoader::new(Arc::new(downloader))),
                registry_packages: RwLock::default(),
                closed: AtomicBool::new(false),
                close_started: AtomicBool::new(false),
                close_result: tokio::sync::watch::channel(None).0,
            }),
        }
    }
    #[must_use]
    pub fn packages(&self) -> Packages {
        Packages {
            client: self.clone(),
        }
    }
    #[must_use]
    pub fn sandboxes(&self) -> Sandboxes {
        Sandboxes {
            client: self.clone(),
        }
    }
    #[deprecated(note = "use `wasmer.packages().load(source)`")]
    pub async fn load_package(&self, source: impl Into<PackageSource>) -> Result<Package> {
        self.packages().load(source).await
    }
    #[must_use]
    #[deprecated(note = "use `wasmer.sandboxes().create()`")]
    pub fn sandbox(&self) -> SandboxBuilder {
        self.sandboxes().create()
    }
    pub async fn shutdown(&self) -> Result<()> {
        self.inner.closed.store(true, Ordering::Release);
        if !self.inner.close_started.swap(true, Ordering::AcqRel) {
            let client = self.clone();
            let completed = self.inner.close_result.clone();
            let sandboxes: Vec<_> = self
                .inner
                .sandboxes
                .lock()
                .unwrap()
                .iter()
                .filter_map(Weak::upgrade)
                .map(|inner| crate::Sandbox { inner })
                .collect();
            // Revoke every sandbox before joining any one provider. A slow
            // callback in one sandbox must not leave a sibling guest running.
            for sandbox in &sandboxes {
                sandbox.begin_close();
            }
            if let Err(error) = self.inner.services.cleanup(async move {
                let mut failure = None;
                for sandbox in sandboxes {
                    if let Err(error) = sandbox.close().await {
                        failure.get_or_insert_with(|| error.to_string());
                    }
                }
                // The cleanup task still holds its lease until it returns.
                client.inner.services.request_close();
                completed.send_replace(Some(failure.map_or(Ok(()), Err)));
                Ok(())
            }) {
                self.inner.services.request_close();
                self.inner
                    .close_result
                    .send_replace(Some(Err(error.to_string())));
            }
        }
        let mut completed = self.inner.close_result.subscribe();
        let result = loop {
            {
                let value = completed.borrow_and_update().clone();
                if let Some(result) = value {
                    break result;
                }
            }
            completed.changed().await.map_err(|_| Error::Task {
                message: "client close owner stopped".into(),
            })?;
        };
        let services = self.inner.services.wait_closed().await;
        result.map_err(|message| Error::Execution { message })?;
        services
    }
    pub(crate) fn ensure_open(&self) -> Result<()> {
        if self.inner.closed.load(Ordering::Acquire) {
            Err(Error::ClientClosed)
        } else {
            Ok(())
        }
    }
    async fn load_package_observed(
        &self,
        source: PackageSource,
        progress: Option<Progress>,
    ) -> Result<Package> {
        self.ensure_open()?;
        let _admission = self.inner.services.admit()?;
        if let PackageSource::Package(package) = source {
            if let Some(progress) = &progress {
                progress.local(&package, true);
            }
            return Ok(package);
        }
        let label = source.label();
        let loader = progress.map_or_else(
            || self.inner.loader.clone(),
            |p| Arc::new(self.inner.loader.observing(p)),
        );
        let result: anyhow::Result<Package> = async {
            match source {
                PackageSource::Registry(specifier) => {
                    let parsed = WasmerPackageSource::from_str(&specifier).map_err(|error| {
                        Error::InvalidPackageSource {
                            package_source: specifier.clone(),
                            message: error.to_string(),
                        }
                    })?;
                    let key = parsed.to_string();
                    if let Some(package) = self
                        .inner
                        .registry_packages
                        .read()
                        .unwrap()
                        .get(&key)
                        .cloned()
                    {
                        if let Some(progress) = loader.progress() {
                            progress.local(&package, true);
                        }
                        return Ok(package);
                    }
                    let summary = self.inner.source.latest(&parsed).await?;
                    let resolution =
                        resolve(&summary.pkg.id, &summary.pkg, self.inner.source.as_ref()).await?;
                    // Register this root's selected closure before any artifact
                    // download; aliases retire their own resolution before sharing it.
                    loader.resolved(Some(&summary), &resolution);
                    let root = loader.load(&summary).await?;
                    let package = self
                        .finish_package(root, resolution, false, vec![], &loader)
                        .await?;
                    self.ensure_open()?;
                    let mut cache = self.inner.registry_packages.write().unwrap();
                    Ok(cache.entry(key).or_insert(package).clone())
                }
                #[cfg(feature = "sys")]
                PackageSource::Path(path) if path.is_dir() => {
                    let manifest = path.join("wasmer.toml");
                    let root: Container =
                        wasmer_package::package::Package::from_manifest(&manifest)?.into();
                    let id = PackageId::Hash(PackageHash::from_sha256_bytes(
                        sha2::Sha256::digest(path.display().to_string().as_bytes()).into(),
                    ));
                    let info =
                        PackageInfo::from_manifest(id.clone(), root.manifest(), root.version())?;
                    let resolution = resolve(&id, &info, self.inner.source.as_ref()).await?;
                    loader.resolved(None, &resolution);
                    let text = std::fs::read_to_string(&manifest)?;
                    let manifest: wasmer_config::package::Manifest = toml::from_str(&text)?;
                    let mounts = manifest
                        .fs
                        .into_iter()
                        .map(|(guest, host)| Ok((guest, path.join(host).canonicalize()?)))
                        .collect::<anyhow::Result<Vec<_>>>()?;
                    self.finish_package(root, resolution, true, mounts, &loader)
                        .await
                }
                #[cfg(feature = "sys")]
                PackageSource::Path(path) => {
                    self.load_container(wasmer_package::utils::from_disk(path)?, &loader)
                        .await
                }
                #[cfg(not(feature = "sys"))]
                PackageSource::Path(_) => Err(Error::CapabilityUnavailable {
                    capability: "loading packages from host paths requires the native SDK",
                }
                .into()),
                PackageSource::Bytes(bytes) if bytes.starts_with(b"\0asm") => {
                    let package = PackageDefinition::from_wasm(bytes).into_package().await?;
                    if let Some(progress) = loader.progress() {
                        progress.local(&package, false);
                    }
                    Ok(package)
                }
                PackageSource::WasmModule {
                    bytes,
                    sha256,
                    validated,
                } => {
                    let package = PackageDefinition::from_wasm(bytes)
                        .into_package_with_digests([("main".to_owned(), sha256)].into(), validated)
                        .await?;
                    if let Some(progress) = loader.progress() {
                        progress.local(&package, false);
                    }
                    Ok(package)
                }
                PackageSource::Bytes(bytes) | PackageSource::Webc(bytes) => {
                    self.load_container(wasmer_package::utils::from_bytes(bytes)?, &loader)
                        .await
                }
                PackageSource::Package(_) => unreachable!(),
            }
        }
        .await;
        if result.is_ok() {
            self.ensure_open()?;
        }
        result.map_err(|error| match error.downcast::<Error>() {
            Ok(error) => error,
            Err(error) if error.is::<QueryError>() => Error::PackageQuery {
                package_source: label,
                message: format!("{error:#}"),
            },
            Err(error) => Error::PackageLoad {
                package_source: label,
                message: format!("{error:#}"),
            },
        })
    }
    async fn load_container(
        &self,
        root: Container,
        loader: &SharedPackageLoader,
    ) -> anyhow::Result<Package> {
        let id = PackageInfo::package_id_from_manifest(root.manifest())?
            .or_else(|| {
                root.webc_hash()
                    .map(|hash| PackageId::Hash(PackageHash::from_sha256_bytes(hash)))
            })
            .ok_or_else(|| anyhow::anyhow!("webc file did not provide its hash"))?;
        let info = PackageInfo::from_manifest(id.clone(), root.manifest(), root.version())?;
        let resolution = resolve(&id, &info, self.inner.source.as_ref()).await?;
        loader.resolved(None, &resolution);
        self.finish_package(root, resolution, false, vec![], loader)
            .await
    }
    async fn finish_package(
        &self,
        root: Container,
        resolution: Resolution,
        local: bool,
        host_mounts: Vec<(String, PathBuf)>,
        loader: &SharedPackageLoader,
    ) -> anyhow::Result<Package> {
        let mut containers = fetch_dependencies(
            &resolution.package,
            &resolution.graph,
            |summary| async move { loader.load(&summary).await },
        )
        .await?;
        containers.insert(resolution.package.root_package.clone(), root);
        // Whether a runner can install the package is the runner's to say, when the
        // package joins a sandbox (`Runner::prepare`).
        let loaded = LoadedPackage::from_containers(resolution, containers)?;
        Ok(Package::from_loaded(loaded, local, host_mounts))
    }
}

impl Packages {
    /// Create a reusable executable package from module bytes and bundled files.
    ///
    /// Does not serialize a WEBC archive, compile modules, or access the registry.
    /// Modules are compiled when a command is executed.
    ///
    /// # Errors
    ///
    /// Returns an error if the client is closed, the definition is invalid,
    /// a module cannot be decoded, or the bundled filesystem cannot be created.
    pub async fn create(&self, definition: PackageDefinition) -> Result<Package> {
        self.client.ensure_open()?;
        definition.into_package().await
    }

    /// Resolve a registry, local, or in-memory package.
    ///
    /// In-memory bytes can contain WEBC or a raw WASI/WASIX module. Raw modules
    /// must export `_start` and get a single command and entrypoint named `main`.
    ///
    /// # Errors
    ///
    /// Returns an error if the client is closed, the source is invalid, package
    /// acquisition fails, or the package cannot be decoded and resolved.
    pub async fn load(&self, source: impl Into<PackageSource>) -> Result<Package> {
        self.load_with_options(source, PackageLoadOptions::default())
            .await
    }

    /// Load one package with operation-scoped progress and cancellation.
    pub async fn load_with_options(
        &self,
        source: impl Into<PackageSource>,
        options: PackageLoadOptions,
    ) -> Result<Package> {
        Ok(self
            .load_many_with_options([source.into()], options)
            .await?
            .remove(0))
    }

    /// Load packages concurrently, preserving input order and sharing downloads.
    pub async fn load_many(
        &self,
        sources: impl IntoIterator<Item = impl Into<PackageSource>>,
    ) -> Result<Vec<Package>> {
        self.load_many_with_options(sources, PackageLoadOptions::default())
            .await
    }

    pub async fn load_many_with_options(
        &self,
        sources: impl IntoIterator<Item = impl Into<PackageSource>>,
        options: PackageLoadOptions,
    ) -> Result<Vec<Package>> {
        use futures::{StreamExt, TryStreamExt};
        self.client.ensure_open()?;
        let sources: Vec<PackageSource> = sources.into_iter().map(Into::into).collect();
        let progress = options
            .observer
            .as_ref()
            .map(|_| Progress::new(sources.len()));
        let work = futures::stream::iter(sources)
            .map(|source| self.client.load_package_observed(source, progress.clone()))
            .buffered(32)
            .try_collect();
        observe(options, progress.clone(), work).await
    }
}

impl Sandboxes {
    /// Begin creating a sandbox.
    ///
    /// Configure the returned builder and await it to finish creation.
    #[must_use]
    pub fn create(&self) -> SandboxBuilder {
        SandboxBuilder::new(self.client.clone())
    }
}

#[cfg(feature = "sys")]
fn absolutize(path: PathBuf) -> Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path);
    }
    std::env::current_dir()
        .map(|current| current.join(path))
        .map_err(|error| Error::Initialization {
            message: format!("unable to determine the current directory: {error}"),
        })
}

#[cfg(feature = "sys")]
fn target_identity() -> String {
    format!(
        "{}-{}-{}",
        std::env::consts::ARCH,
        std::env::consts::OS,
        std::env::consts::FAMILY
    )
}

/// The registry `config` names, with its token.
fn registry_backend(
    config: &RegistryConfig,
    http_client: &Arc<dyn HttpClient + Send + Sync>,
) -> Result<BackendSource> {
    let endpoint = config
        .endpoint
        .as_deref()
        .unwrap_or(BackendSource::WASMER_PROD_ENDPOINT);
    let url = endpoint.parse().map_err(|error| Error::Initialization {
        message: format!("invalid registry endpoint `{endpoint}`: {error}"),
    })?;
    let mut backend = BackendSource::new(url, http_client.clone());
    if let Some(token) = &config.token {
        backend = backend.with_auth_token(token.clone());
    }
    Ok(backend)
}

/// Download credentials: `config.download_tokens`, and `config.token` for the
/// registry's own host when the map does not name it.
fn download_tokens(config: &RegistryConfig, backend: &BackendSource) -> BTreeMap<String, String> {
    let mut tokens = config.download_tokens.clone();
    if let Some(token) = &config.token {
        tokens
            .entry(backend.registry_endpoint().authority().to_owned())
            .or_insert_with(|| token.clone());
    }
    tokens
}

/// The registry query cache: `cache-v1/registry` for Wasmer's production registry,
/// as before endpoints were configurable, and a folder per endpoint for any other, so
/// that one registry's answers never serve another's queries.
#[cfg(feature = "sys")]
fn registry_cache_dir(root: &std::path::Path, backend: &BackendSource) -> PathBuf {
    let endpoint = backend.registry_endpoint().as_str();
    if endpoint == BackendSource::WASMER_PROD_ENDPOINT {
        return root.join("cache-v1/registry");
    }
    let folder = endpoint.replace(|c| "/:?&=#%\\".contains(c), "_");
    root.join("cache-v1/registries").join(folder)
}

#[cfg(all(test, feature = "sys"))]
mod tests {
    use std::{
        collections::VecDeque,
        path::{Path, PathBuf},
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use futures::future::BoxFuture;
    use http::{HeaderMap, StatusCode};
    use tempfile::TempDir;
    use wasmer_package::{
        http::{HttpClient, HttpRequest, HttpResponse},
        resolver::WebcHash,
    };

    use super::{CacheConfig, RegistryConfig, Wasmer, WasmerConfig};

    #[derive(Debug, Default)]
    struct MockHttpClient {
        responses: Mutex<VecDeque<HttpResponse>>,
        requests: AtomicUsize,
        /// Each request's URL and `Authorization` header.
        seen: Mutex<Vec<(String, Option<String>)>>,
    }

    impl MockHttpClient {
        fn new(responses: impl IntoIterator<Item = HttpResponse>) -> Self {
            Self {
                responses: Mutex::new(responses.into_iter().collect()),
                ..Self::default()
            }
        }

        fn requests(&self) -> usize {
            self.requests.load(Ordering::Acquire)
        }

        fn seen(&self) -> Vec<(String, Option<String>)> {
            self.seen.lock().unwrap().clone()
        }
    }

    impl HttpClient for MockHttpClient {
        fn request(&self, request: HttpRequest) -> BoxFuture<'_, anyhow::Result<HttpResponse>> {
            self.requests.fetch_add(1, Ordering::AcqRel);
            let authorization = request
                .headers
                .get(http::header::AUTHORIZATION)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            self.seen
                .lock()
                .unwrap()
                .push((request.url.to_string(), authorization));
            let response = self
                .responses
                .lock()
                .expect("mock response lock poisoned")
                .pop_front();
            Box::pin(
                async move { response.ok_or_else(|| anyhow::anyhow!("unexpected HTTP request")) },
            )
        }
    }

    /// The registry's answer for `sdk-test/cache@1.0.0`, then the download of `webc`
    /// from `https://packages.test/cache.webc`.
    fn registry_responses(webc: &bytes::Bytes) -> [HttpResponse; 2] {
        let hash = WebcHash::sha256(webc);
        let container =
            wasmer_package::utils::from_bytes(webc.clone()).expect("decode package fixture");
        let manifest = serde_json::to_string(container.manifest()).expect("serialize manifest");
        let release = serde_json::json!({
            "version": "1.0.0",
            "isArchived": false,
            "v2": {
                "webcManifest": manifest,
                "piritaDownloadUrl": "https://packages.test/cache.webc",
                "piritaSha256Hash": hash.as_hex(),
            },
            "v3": {
                "webcManifest": manifest,
                "piritaDownloadUrl": "https://packages.test/cache.webc",
                "piritaSha256Hash": hash.as_hex(),
            },
        });
        let registry_response = HttpResponse {
            body: Some(
                serde_json::to_vec(&serde_json::json!({
                    "data": {
                        "getPackage": {
                            "packageName": "cache",
                            "namespace": "sdk-test",
                            "versions": [release],
                        },
                        "info": {
                            "defaultFrontend": "https://wasmer.io/",
                        },
                    },
                }))
                .expect("serialize registry response"),
            ),
            redirected: false,
            status: StatusCode::OK,
            headers: HeaderMap::new(),
        };
        let package_response = HttpResponse {
            body: Some(webc.to_vec()),
            redirected: false,
            status: StatusCode::OK,
            headers: HeaderMap::new(),
        };
        [registry_response, package_response]
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn configured_registry_endpoint_and_tokens_reach_their_requests() {
        let fixture = TempDir::new().expect("create package fixture");
        let webc = registry_fixture(fixture.path());
        let state = TempDir::new().expect("create cache fixture");
        let config = WasmerConfig {
            cache: CacheConfig {
                root: state.path().join(".wasmer"),
                ..Default::default()
            },
            registry: RegistryConfig {
                endpoint: Some("https://registry.test/graphql".into()),
                token: Some("registry-secret".into()),
                download_tokens: [("packages.test".to_owned(), "download-secret".to_owned())]
                    .into(),
                ..RegistryConfig::default()
            },
            ..WasmerConfig::default()
        };
        let http = Arc::new(MockHttpClient::new(registry_responses(&webc)));
        let client = Wasmer::new_with_http_client(config, http.clone()).expect("create client");
        client
            .packages()
            .load("sdk-test/cache@1.0.0")
            .await
            .expect("load from the configured registry");

        assert_eq!(
            http.seen(),
            [
                (
                    "https://registry.test/graphql".to_owned(),
                    Some("Bearer registry-secret".to_owned())
                ),
                (
                    "https://packages.test/cache.webc".to_owned(),
                    Some("Bearer download-secret".to_owned())
                ),
            ]
        );
        // Another registry's answers never land in production's query cache.
        let caches = state.path().join(".wasmer/cache-v1");
        assert!(!caches.join("registry").exists());
        assert!(
            caches
                .join("registries/https___registry.test_graphql")
                .is_dir()
        );
    }

    /// The registry has no v3 file for a package published as webc v2: it lists the v2
    /// file as the v3 distribution too.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_webc_v2_file_the_registry_lists_as_v3_loads() {
        let fixture = TempDir::new().expect("create package fixture");
        let v2 = webc::migration::v3_to_v2(registry_fixture(fixture.path()))
            .expect("convert the fixture to webc v2")
            .into_bytes();
        assert_eq!(webc::detect(v2.as_ref()).unwrap(), webc::Version::V2);
        let state = TempDir::new().expect("create cache fixture");
        let config = WasmerConfig {
            cache: CacheConfig {
                root: state.path().join(".wasmer"),
                ..Default::default()
            },
            ..WasmerConfig::default()
        };
        let http = Arc::new(MockHttpClient::new(registry_responses(&v2)));
        let client = Wasmer::new_with_http_client(config, http).expect("create client");

        let package = client
            .packages()
            .load("sdk-test/cache@1.0.0")
            .await
            .expect("load a webc v2 package");

        assert_eq!(package.id(), "sdk-test/cache@1.0.0");
        assert!(package.command("echo").is_ok());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn offline_clients_resolve_local_packages_without_http() {
        let fixture = TempDir::new().expect("create package fixture");
        let webc = registry_fixture(fixture.path());
        let registry = TempDir::new().expect("create local registry");
        let file = registry.path().join("sdk-test/cache/1.0.0.webc");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, &webc).unwrap();

        let state = TempDir::new().expect("create cache fixture");
        let offline = |local: PathBuf, http: Arc<MockHttpClient>| {
            Wasmer::new_with_http_client(
                WasmerConfig {
                    cache: CacheConfig {
                        root: state.path().join(".wasmer"),
                        ..Default::default()
                    },
                    registry: RegistryConfig {
                        local_packages: vec![local],
                        offline: true,
                        ..RegistryConfig::default()
                    },
                    ..WasmerConfig::default()
                },
                http,
            )
        };

        // A directory is queried like a registry, naming packages by their path.
        let http = Arc::new(MockHttpClient::default());
        let client = offline(registry.path().to_owned(), http.clone()).expect("offline client");
        let package = client
            .packages()
            .load("sdk-test/cache@1.0.0")
            .await
            .expect("load from the local registry");
        assert_eq!(package.id(), "sdk-test/cache@1.0.0");
        // Offline, nothing else resolves.
        let missing = client.packages().load("sdk-test/missing").await;
        let error = missing.expect_err("the package does not exist");
        assert!(
            matches!(error, crate::Error::PackageQuery { .. }),
            "{error:?}"
        );
        assert_eq!(error.code(), "PACKAGE_LOAD_FAILED");
        assert_eq!(http.requests(), 0);

        // A file is read up front and named by its manifest's `wapm` annotation, as
        // `wasmer run --use` does. This fixture's manifest carries no name, so
        // the file is only reachable by hash: accepted, but no name resolves.
        let http = Arc::new(MockHttpClient::default());
        let client = offline(file, http.clone()).expect("offline client");
        assert!(
            client
                .packages()
                .load("sdk-test/cache@1.0.0")
                .await
                .is_err()
        );
        assert_eq!(http.requests(), 0);

        let error = offline(registry.path().join("missing.webc"), http)
            .expect_err("a missing local package fails the client");
        assert_eq!(error.code(), "INITIALIZATION_ERROR", "{error}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn registry_metadata_and_packages_survive_a_fresh_client() {
        let fixture = TempDir::new().expect("create package fixture");
        let webc = registry_fixture(fixture.path());
        let hash = WebcHash::sha256(&webc);
        let [registry_response, package_response] = registry_responses(&webc);

        let state = TempDir::new().expect("create cache fixture");
        let config = WasmerConfig {
            cache: CacheConfig {
                root: state.path().join(".wasmer"),
                ..Default::default()
            },
            ..WasmerConfig::default()
        };
        let online = Arc::new(MockHttpClient::new([registry_response, package_response]));
        let client = Wasmer::new_with_http_client(config.clone(), online.clone());
        let client = client.expect("create online client");
        let first = client
            .packages()
            .load("sdk-test/cache@1.0.0")
            .await
            .expect("load registry package");
        let in_memory = client
            .packages()
            .load("sdk-test/cache@1.0.0")
            .await
            .expect("reuse loaded registry package");

        assert!(Arc::ptr_eq(&first.inner, &in_memory.inner));
        assert_eq!(online.requests(), 2);
        drop(first);
        drop(in_memory);
        drop(client);

        let offline = Arc::new(MockHttpClient::default());
        let client = Wasmer::new_with_http_client(config, offline.clone())
            .expect("create cache-only client");
        let cached = client
            .packages()
            .load("sdk-test/cache@1.0.0")
            .await
            .expect("load registry package entirely from disk");

        assert_eq!(cached.id(), "sdk-test/cache@1.0.0");
        assert_eq!(offline.requests(), 0);
        assert!(state.path().join(".wasmer/cache-v1/registry").is_dir());
        assert!(
            state
                .path()
                .join(".wasmer/cache-v1/packages")
                .join(format!("{}.bin", hash.as_hex()))
                .is_file()
        );
    }

    #[derive(Debug, Default)]
    struct FirstChunkGate {
        arrived: tokio::sync::Notify,
        resume: tokio::sync::Notify,
    }

    #[derive(Debug)]
    struct StreamingHttp {
        metadata: Vec<u8>,
        bytes: Vec<u8>,
        downloads: AtomicUsize,
        cancelled: Arc<AtomicUsize>,
        first_chunk_gate: Option<Arc<FirstChunkGate>>,
    }
    impl HttpClient for StreamingHttp {
        fn request(&self, _request: HttpRequest) -> BoxFuture<'_, anyhow::Result<HttpResponse>> {
            Box::pin(async {
                Ok(HttpResponse {
                    body: Some(self.metadata.clone()),
                    redirected: false,
                    status: StatusCode::OK,
                    headers: HeaderMap::new(),
                })
            })
        }
        fn request_with_body_progress(
            &self,
            _request: HttpRequest,
            progress: wasmer_package::http::HttpBodyObserver,
        ) -> BoxFuture<'_, anyhow::Result<HttpResponse>> {
            Box::pin(async move {
                let first_request = self.downloads.fetch_add(1, Ordering::SeqCst) == 0;
                struct DropCount(Arc<AtomicUsize>, bool);
                impl Drop for DropCount {
                    fn drop(&mut self) {
                        if !self.1 {
                            self.0.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                }
                let mut guard = DropCount(self.cancelled.clone(), false);
                let headers = HeaderMap::new();
                progress(wasmer_package::http::HttpBodyEvent::Head {
                    status: StatusCode::OK,
                    headers: &headers,
                    cached: false,
                });
                let mut body = Vec::with_capacity(self.bytes.len());
                let chunk_size = self.bytes.len().div_ceil(4);
                for end in (chunk_size..self.bytes.len())
                    .step_by(chunk_size)
                    .chain([self.bytes.len()])
                {
                    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                    let chunk = &self.bytes[body.len()..end];
                    body.extend_from_slice(chunk);
                    progress(wasmer_package::http::HttpBodyEvent::Chunk(chunk));
                    if first_request
                        && end == chunk_size
                        && let Some(gate) = &self.first_chunk_gate
                    {
                        gate.arrived.notify_one();
                        gate.resume.notified().await;
                    }
                }
                guard.1 = true;
                Ok(HttpResponse {
                    body: Some(body),
                    redirected: false,
                    status: StatusCode::OK,
                    headers,
                })
            })
        }
    }

    fn streaming_fixture(known_size: bool) -> (TempDir, Arc<StreamingHttp>) {
        let dir = TempDir::new().unwrap();
        let bytes = registry_fixture(dir.path());
        let container = wasmer_package::utils::from_bytes(bytes.clone()).unwrap();
        let distribution = serde_json::json!({
            "webcManifest": serde_json::to_string(container.manifest()).unwrap(),
            "piritaDownloadUrl": "https://packages.test/cache.webc",
            "piritaSha256Hash": WebcHash::sha256(&bytes).as_hex(),
            "webcSize": if known_size { Some(bytes.len()) } else { None },
        });
        let metadata = serde_json::to_vec(&serde_json::json!({ "data": {
            "getPackage": { "packageName":"cache", "namespace":"sdk-test", "versions":[{
                "version":"1.0.0", "isArchived":false, "v2":distribution, "v3":distribution }] },
            "info":{"defaultFrontend":"https://wasmer.io/"}
        }}))
        .unwrap();
        (
            dir,
            Arc::new(StreamingHttp {
                metadata,
                bytes: bytes.to_vec(),
                downloads: AtomicUsize::new(0),
                cancelled: Arc::default(),
                first_chunk_gate: None,
            }),
        )
    }

    #[tokio::test]
    async fn package_progress_streams_deduplicates_and_reports_cache_hits() {
        use crate::{PackageLoadOptions, PackageLoadPhase};
        for known in [true, false] {
            let (_fixture, http) = streaming_fixture(known);
            let cache = TempDir::new().unwrap();
            let config = WasmerConfig {
                cache: CacheConfig {
                    root: cache.path().into(),
                    ..Default::default()
                },
                ..Default::default()
            };
            let client = Wasmer::new_with_http_client(config.clone(), http.clone()).unwrap();
            let events = Arc::new(Mutex::new(Vec::new()));
            let captured = events.clone();
            let packages = client
                .packages()
                .load_many_with_options(
                    ["sdk-test/cache", "sdk-test/cache@1.0.0"],
                    PackageLoadOptions::default()
                        .on_progress(move |p| captured.lock().unwrap().push(p)),
                )
                .await
                .unwrap();
            assert_eq!(packages.len(), 2);
            assert_eq!(http.downloads.load(Ordering::SeqCst), 1);
            {
                let events = events.lock().unwrap();
                assert!(events.iter().any(|p| p.download.downloaded_bytes > 0
                    && p.download.downloaded_bytes < http.bytes.len() as u64));
                let partial = events
                    .iter()
                    .find(|p| {
                        p.download.downloaded_bytes > 0
                            && p.download.downloaded_bytes < http.bytes.len() as u64
                    })
                    .unwrap();
                assert_eq!(partial.download.percent.is_some(), known);
                let ready = events.last().unwrap();
                assert_eq!(ready.phase, PackageLoadPhase::Ready);
                assert_eq!(ready.packages.len(), 1);
                assert_eq!(ready.download.downloaded_bytes, http.bytes.len() as u64);
                assert_eq!(ready.download.percent, Some(100.0));
            }
            // A fresh client exercises the persistent cache, not just loaded handles.
            let fresh = Wasmer::new_with_http_client(config, http.clone()).unwrap();
            let cached = Arc::new(Mutex::new(Vec::new()));
            let captured = cached.clone();
            fresh
                .packages()
                .load_with_options(
                    "sdk-test/cache",
                    PackageLoadOptions::default()
                        .on_progress(move |p| captured.lock().unwrap().push(p)),
                )
                .await
                .unwrap();
            assert_eq!(http.downloads.load(Ordering::SeqCst), 1);
            let cached = cached.lock().unwrap();
            let ready = cached.last().unwrap();
            assert!(ready.packages.iter().all(|p| p.cached));
            assert_eq!(ready.download.downloaded_bytes, 0);
            assert_eq!(ready.download.total_bytes, Some(0));
        }
    }

    /// Hold one real resolver query while the other alias downloads, without
    /// changing the backend's metadata parsing or selected dependency graph.
    #[derive(Debug)]
    struct GatedSource {
        inner: Arc<dyn wasmer_package::resolver::Source + Send + Sync>,
        blocked: String,
        started: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }
    #[async_trait::async_trait]
    impl wasmer_package::resolver::Source for GatedSource {
        async fn query(
            &self,
            package: &wasmer_config::package::PackageSource,
        ) -> std::result::Result<
            Vec<wasmer_package::resolver::PackageSummary>,
            wasmer_package::resolver::QueryError,
        > {
            if package.to_string() == self.blocked {
                self.started.notify_one();
                self.release.notified().await;
            }
            self.inner.query(package).await
        }
    }

    #[tokio::test]
    async fn aggregate_waits_for_each_aliased_root_to_resolve_before_using_known_totals() {
        use crate::{PackageLoadOptions, PackageLoadPhase};
        use std::str::FromStr;

        let (_fixture, http) = streaming_fixture(true);
        let cache = TempDir::new().unwrap();
        let mut client = Wasmer::new_with_http_client(
            WasmerConfig {
                cache: CacheConfig {
                    root: cache.path().into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            http.clone(),
        )
        .unwrap();
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let inner = Arc::get_mut(&mut client.inner).unwrap();
        inner.source = Arc::new(GatedSource {
            inner: inner.source.clone(),
            blocked: wasmer_config::package::PackageSource::from_str("sdk-test/cache@1.0.0")
                .unwrap()
                .to_string(),
            started: started.clone(),
            release: release.clone(),
        });
        let events = Arc::new(Mutex::new(Vec::new()));
        let captured = events.clone();
        let partial = Arc::new(tokio::sync::Notify::new());
        let seen_partial = partial.clone();
        let size = http.bytes.len() as u64;
        let options = PackageLoadOptions::default().on_progress(move |progress| {
            let unresolved_partial = progress.phase == PackageLoadPhase::Resolving
                && progress.download.downloaded_bytes > 0
                && progress.download.downloaded_bytes < size;
            captured.lock().unwrap().push(progress);
            if unresolved_partial {
                seen_partial.notify_one();
            }
        });
        let api = client.packages();
        let mut load = Box::pin(
            api.load_many_with_options(["sdk-test/cache", "sdk-test/cache@1.0.0"], options),
        );
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::select! {
                result = &mut load => panic!("load finished before gated resolution: {result:?}"),
                () = started.notified() => {}
            }
            tokio::select! {
                result = &mut load => panic!("load finished before unresolved partial progress: {result:?}"),
                () = partial.notified() => {}
            }
        }).await.expect("other alias must download while one root remains unresolved");
        {
            let events = events.lock().unwrap();
            let unresolved = events
                .iter()
                .find(|p| p.download.downloaded_bytes > 0)
                .unwrap();
            assert_eq!(unresolved.phase, PackageLoadPhase::Resolving);
            assert_eq!(unresolved.download.total_bytes, None);
            assert_eq!(unresolved.download.percent, None);
            assert_eq!(unresolved.packages.len(), 1);
            assert_eq!(unresolved.packages[0].download.total_bytes, Some(size));
        }
        release.notify_one();
        let packages = tokio::time::timeout(std::time::Duration::from_secs(5), load)
            .await
            .expect("released alias must join the shared download")
            .unwrap();
        assert_eq!(packages.len(), 2);
        assert_eq!(http.downloads.load(Ordering::SeqCst), 1);
        {
            let events = events.lock().unwrap();
            assert!(
                events
                    .iter()
                    .any(|p| p.phase == PackageLoadPhase::Downloading
                        && p.download.downloaded_bytes > 0
                        && p.download.downloaded_bytes < size
                        && p.download.total_bytes == Some(size)
                        && p.download.percent.is_some())
            );
            let ready = events.last().unwrap();
            assert_eq!(ready.phase, PackageLoadPhase::Ready);
            assert_eq!(ready.packages.len(), 1);
            assert_eq!(ready.download.downloaded_bytes, size);
            assert_eq!(ready.download.total_bytes, Some(size));
        }
        client.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn cancelled_alias_does_not_leave_the_observed_survivor_resolving() {
        use crate::{PackageLoadCancellation, PackageLoadOptions, PackageLoadPhase};
        use std::time::Duration;
        use tokio::sync::Notify;

        let (_fixture, mut http) = streaming_fixture(true);
        let gate = Arc::new(FirstChunkGate::default());
        Arc::get_mut(&mut http).unwrap().first_chunk_gate = Some(gate.clone());
        let cache = TempDir::new().unwrap();
        let client = Wasmer::new_with_http_client(
            WasmerConfig {
                cache: CacheConfig {
                    root: cache.path().into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            http.clone(),
        )
        .unwrap();
        let token = PackageLoadCancellation::default();
        let canceled_events = Arc::new(Mutex::new(Vec::new()));
        let kept_events = Arc::new(Mutex::new(Vec::new()));
        let canceled_joined = Arc::new(Notify::new());
        let kept_joined = Arc::new(Notify::new());
        let observed = |events: Arc<Mutex<Vec<_>>>, joined: Arc<Notify>| {
            PackageLoadOptions::default().on_progress(move |p| {
                if p.packages
                    .iter()
                    .any(|p| p.phase == PackageLoadPhase::Downloading)
                {
                    joined.notify_one();
                }
                events.lock().unwrap().push(p);
            })
        };
        let canceled_options =
            observed(canceled_events.clone(), canceled_joined.clone()).cancellation(token.clone());
        let kept_options = observed(kept_events.clone(), kept_joined.clone());
        let cached_events = Arc::new(Mutex::new(Vec::new()));
        let captured = cached_events.clone();
        let api = client.packages();

        let outcome = tokio::time::timeout(Duration::from_secs(5), async {
            let (canceled, kept, _) = tokio::join!(
                async {
                    let result = api
                        .load_with_options("sdk-test/cache", canceled_options)
                        .await;
                    gate.resume.notify_one();
                    result
                },
                api.load_with_options("sdk-test/cache@1.0.0", kept_options),
                async {
                    // Resolution registers a package before it joins the shared flight.
                    // A per-package Downloading event comes from the flight itself.
                    tokio::join!(
                        canceled_joined.notified(),
                        kept_joined.notified(),
                        gate.arrived.notified(),
                    );
                    token.cancel();
                },
            );
            let cached = api
                .load_with_options(
                    "sdk-test/cache@1.0.0",
                    PackageLoadOptions::default()
                        .on_progress(move |p| captured.lock().unwrap().push(p)),
                )
                .await;
            (canceled, kept, cached)
        })
        .await;
        // The timeout drops both load futures before shutdown, including any paused body.
        tokio::time::timeout(Duration::from_secs(5), client.shutdown())
            .await
            .expect("client shutdown timed out")
            .unwrap();
        let (canceled, kept, cached) = outcome.expect("shared download rendezvous timed out");
        assert!(matches!(canceled, Err(crate::Error::Cancelled)));
        assert!(kept.is_ok());
        assert_eq!(http.downloads.load(Ordering::SeqCst), 1);
        assert_eq!(http.cancelled.load(Ordering::SeqCst), 0);
        assert!(
            canceled_events
                .lock()
                .unwrap()
                .iter()
                .all(|p| p.phase != PackageLoadPhase::Ready)
        );
        {
            let events = kept_events.lock().unwrap();
            let size = http.bytes.len() as u64;
            for p in events.iter().filter(|p| p.download.downloaded_bytes > 0) {
                assert_ne!(p.phase, PackageLoadPhase::Resolving);
                assert_eq!(p.download.total_bytes, Some(size));
            }
            let ready = events.last().unwrap();
            assert_eq!(ready.phase, PackageLoadPhase::Ready);
            assert_eq!(ready.packages.len(), 1);
            assert_eq!(ready.download.downloaded_bytes, size);
            assert_eq!(ready.download.total_bytes, Some(size));
            assert_eq!(ready.download.percent, Some(100.0));
        }
        cached.unwrap();
        {
            let events = cached_events.lock().unwrap();
            let ready = events.last().unwrap();
            assert_eq!(ready.phase, PackageLoadPhase::Ready);
            assert_eq!(ready.download.downloaded_bytes, 0);
            assert_eq!(ready.download.total_bytes, Some(0));
            assert!(ready.packages.iter().all(|p| p.cached));
        }
    }

    #[tokio::test]
    async fn cancelling_last_subscriber_aborts_download() {
        use crate::{PackageLoadCancellation, PackageLoadOptions};
        use std::time::Duration;

        let (_fixture, mut http) = streaming_fixture(true);
        let gate = Arc::new(FirstChunkGate::default());
        Arc::get_mut(&mut http).unwrap().first_chunk_gate = Some(gate.clone());
        let cache = TempDir::new().unwrap();
        let client = Wasmer::new_with_http_client(
            WasmerConfig {
                cache: CacheConfig {
                    root: cache.path().into(),
                    ..Default::default()
                },
                ..Default::default()
            },
            http.clone(),
        )
        .unwrap();
        let token = PackageLoadCancellation::default();
        let api = client.packages();
        let outcome = tokio::time::timeout(Duration::from_secs(5), async {
            let (result, _) = tokio::join!(
                api.load_with_options(
                    "sdk-test/cache",
                    PackageLoadOptions::default().cancellation(token.clone()),
                ),
                async {
                    gate.arrived.notified().await;
                    token.cancel();
                },
            );
            result
        })
        .await;
        tokio::time::timeout(Duration::from_secs(5), client.shutdown())
            .await
            .expect("client shutdown timed out")
            .unwrap();
        assert!(matches!(
            outcome.expect("cancellation timed out"),
            Err(crate::Error::Cancelled)
        ));
        assert_eq!(http.downloads.load(Ordering::SeqCst), 1);
        assert_eq!(http.cancelled.load(Ordering::SeqCst), 1);
    }

    fn registry_fixture(directory: &Path) -> bytes::Bytes {
        let manifest = r#"
[package]
name = "sdk-test/cache"
version = "1.0.0"
description = "SDK cache fixture"
entrypoint = "echo"

[[module]]
name = "echo"
source = "echo.wasm"
abi = "wasi"

[[command]]
name = "echo"
module = "echo"
"#;
        std::fs::write(directory.join("wasmer.toml"), manifest).expect("write manifest");
        std::fs::write(
            directory.join("echo.wasm"),
            wat::parse_str("(module (func (export \"_start\")))").expect("compile fixture"),
        )
        .expect("write module");
        wasmer_package::package::Package::from_manifest(directory.join("wasmer.toml"))
            .expect("build package")
            .serialize()
            .expect("serialize package")
    }
}
