#![allow(clippy::missing_errors_doc, clippy::must_use_candidate)]
// The SDK futures hold kernel types whose `Send` proof exceeds the default depth.
#![recursion_limit = "256"]

mod error;
mod guest_stream;
mod package_progress;
mod policy;
mod routes;
mod runtime;
pub use guest_stream::GuestStreamCore;
pub use package_progress::*;
pub use policy::{
    ConnectAnswer, ConnectHandler, ConnectReply, PolicyConnection, PolicyFunctions, PolicyLists,
    PolicyQuestion, ResolveAnswer, ResolveHandler, ResolveReply, SniffProtocol, SniffedPort,
};
pub use routes::{
    HttpHeader, Route, RouteHandler, RouteReply, RouteRequest, RouteResponse, RouteTarget,
};

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, PoisonError},
    time::Duration,
};

pub use error::SdkError;
use runtime::RuntimeContext;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use wasmer_sdk::{
    AutoPublish, Command, CommandRef, ExitReason, FileType, NetworkPolicy, Output, Package,
    PackageSource, PortProtocol, Process, ProcessHandle, ProcessStderr, ProcessStdin,
    ProcessStdout, Sandbox, SandboxFileSystem, Stdio, Wasmer, WasmerConfig, net::Network,
};

uniffi::setup_scaffolding!();

const DEFAULT_OUTPUT_BYTES: u64 = 16 * 1024 * 1024;

/// An in-memory package definition shared with the SDK core.
#[derive(Clone, Debug, uniffi::Record)]
pub struct PackageDefinition {
    pub modules: HashMap<String, Vec<u8>>,
    pub commands: HashMap<String, PackageCommandDefinition>,
    pub entrypoint: Option<String>,
    pub files: HashMap<String, Vec<u8>>,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct PackageCommandDefinition {
    pub module: String,
}

impl From<PackageDefinition> for wasmer_sdk::PackageDefinition {
    fn from(value: PackageDefinition) -> Self {
        Self {
            modules: value
                .modules
                .into_iter()
                .map(|(name, bytes)| (name, bytes.into()))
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
                .map(|(path, bytes)| (path, bytes.into()))
                .collect(),
        }
    }
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct ClientOptions {
    pub cache_root: Option<String>,
    pub output_bytes: Option<u64>,
}

/// The network of [`WasmerCore::create_sandbox`], kept for the bindings that call it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum NetworkMode {
    Disabled,
    /// `host()`, with private guest listeners.
    Host,
}

/// Where a sandbox's network leaves: no network, or an exit of `wasmer_sdk::net`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum NetworkExit {
    Disabled,
    /// `host()`: the kernel's own host network, with private guest listeners.
    Host,
    /// `offline()`: loopback only.
    Offline,
}

/// A host address forwarded to a guest port: connections (TCP) or datagrams (`udp`).
#[derive(Clone, Debug, uniffi::Record)]
pub struct PublishedPort {
    /// `IP:PORT`.
    pub host: String,
    pub guest_port: u16,
    pub udp: bool,
}

/// Where the guest's listeners show up on the host as they listen.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum AutoPublishMode {
    Off,
    /// On the host address the guest binds.
    Same,
    /// On the host's loopback.
    Loopback,
}

/// One layer around a network.
#[derive(Clone, Debug, uniffi::Enum)]
pub enum NetworkLayer {
    /// `policy`: lists that admit or refuse names and addresses, and functions that decide
    /// what the lists leave open.
    Policy {
        lists: PolicyLists,
        functions: PolicyFunctions,
    },
    /// `routes`: names whose HTTP requests are answered from the host. Routes right around
    /// routes are one map with them.
    Routes { routes: Vec<Route> },
}

/// A sandbox's network: an exit, the layers around it (innermost first), and what reaches
/// its listeners from the host.
#[derive(Clone, Debug, uniffi::Record)]
pub struct NetworkOptions {
    pub exit: NetworkExit,
    pub layers: Vec<NetworkLayer>,
    pub publish: Vec<PublishedPort>,
    pub auto_publish: AutoPublishMode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum InputMode {
    Closed,
    Pipe,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum OutputMode {
    Pipe,
    Capture,
    Discard,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum ProcessExitReason {
    Exited,
    Terminated,
    Timeout,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum FileKind {
    File,
    Directory,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct RunOptions {
    pub input: Option<Vec<u8>>,
    pub timeout_ms: Option<u64>,
    pub output_bytes: Option<u64>,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct SpawnOptions {
    pub timeout_ms: Option<u64>,
    pub output_bytes: Option<u64>,
    pub stdin: InputMode,
    pub stdout: OutputMode,
    pub stderr: OutputMode,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct ProcessOutput {
    pub exit_code: i32,
    pub reason: ProcessExitReason,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct FileStat {
    pub kind: FileKind,
    pub size: u64,
}

#[derive(Clone, Debug, uniffi::Record)]
pub struct DirectoryEntry {
    pub name: String,
    pub kind: FileKind,
    pub size: u64,
}

#[derive(Debug, uniffi::Object)]
pub struct WasmerCore {
    context: Arc<RuntimeContext>,
    inner: Wasmer,
}

#[uniffi::export]
impl WasmerCore {
    #[uniffi::constructor]
    pub fn new(options: ClientOptions) -> Result<Arc<Self>, SdkError> {
        let context = RuntimeContext::new()?;
        let output_bytes = checked_usize(
            "output_bytes",
            options.output_bytes.unwrap_or(DEFAULT_OUTPUT_BYTES),
        )?;
        let mut config = WasmerConfig {
            output_bytes,
            ..WasmerConfig::default()
        };
        if let Some(cache_root) = options.cache_root {
            config.cache.root = PathBuf::from(cache_root);
        }
        let inner = {
            let _guard = context.enter();
            Wasmer::with_config(config).map_err(SdkError::from)?
        };
        Ok(Arc::new(Self { context, inner }))
    }

    pub async fn create_package(
        &self,
        definition: PackageDefinition,
    ) -> Result<Arc<PackageCore>, SdkError> {
        let client = self.inner.clone();
        let package = self
            .context
            .sdk(async move { client.packages().create(definition.into()).await })
            .await?;
        Ok(Arc::new(PackageCore::new(
            Arc::clone(&self.context),
            package,
        )))
    }

    pub async fn load_package_registry(
        &self,
        specifier: String,
    ) -> Result<Arc<PackageCore>, SdkError> {
        let client = self.inner.clone();
        let package = self
            .context
            .sdk(async move { client.packages().load(specifier).await })
            .await?;
        Ok(Arc::new(PackageCore::new(
            Arc::clone(&self.context),
            package,
        )))
    }

    pub async fn load_package_path(&self, path: String) -> Result<Arc<PackageCore>, SdkError> {
        let client = self.inner.clone();
        let package = self
            .context
            .sdk(async move {
                client
                    .packages()
                    .load(PackageSource::path(PathBuf::from(path)))
                    .await
            })
            .await?;
        Ok(Arc::new(PackageCore::new(
            Arc::clone(&self.context),
            package,
        )))
    }

    pub async fn load_package_bytes(&self, bytes: Vec<u8>) -> Result<Arc<PackageCore>, SdkError> {
        let client = self.inner.clone();
        let package = self
            .context
            .sdk(async move { client.packages().load(PackageSource::bytes(bytes)).await })
            .await?;
        Ok(Arc::new(PackageCore::new(
            Arc::clone(&self.context),
            package,
        )))
    }

    pub async fn create_sandbox(
        &self,
        packages: Vec<Arc<PackageCore>>,
        files: HashMap<String, Vec<u8>>,
        env: HashMap<String, String>,
        network: NetworkMode,
    ) -> Result<Arc<SandboxCore>, SdkError> {
        let exit = match network {
            NetworkMode::Disabled => NetworkExit::Disabled,
            NetworkMode::Host => NetworkExit::Host,
        };
        let network = NetworkOptions {
            exit,
            layers: Vec::new(),
            publish: Vec::new(),
            auto_publish: AutoPublishMode::Off,
        };
        self.create_sandbox_with_network(packages, files, env, network)
            .await
    }

    pub async fn create_sandbox_with_network(
        &self,
        packages: Vec<Arc<PackageCore>>,
        files: HashMap<String, Vec<u8>>,
        env: HashMap<String, String>,
        network: NetworkOptions,
    ) -> Result<Arc<SandboxCore>, SdkError> {
        let mut builder = self
            .inner
            .sandboxes()
            .create()
            .network(network_description(network.exit, network.layers))
            .auto_publish(match network.auto_publish {
                AutoPublishMode::Off => AutoPublish::Off,
                AutoPublishMode::Same => AutoPublish::SameAddress,
                AutoPublishMode::Loopback => AutoPublish::Loopback,
            });
        for port in network.publish {
            let host = port.host.parse().map_err(|_| {
                SdkError::invalid_argument(format!(
                    "`publish`: `{}` is not a host address, as in `127.0.0.1:8080`",
                    port.host
                ))
            })?;
            let protocol = if port.udp {
                PortProtocol::Udp
            } else {
                PortProtocol::Tcp
            };
            builder = builder.publish(host, port.guest_port, protocol);
        }
        // The extensions every sandbox gets besides WASIX, each made for one command.
        #[cfg(feature = "sys")]
        {
            builder = builder.extension_per_command(
                wasmer_c_api_imports_extension::WasmCapiExtension::for_command,
            );
        }
        #[cfg(feature = "napi-v8")]
        {
            builder = builder.extension_per_command(|scope| {
                wasmer_napi::NapiExtension::for_command(wasmer_napi::NapiCtx::default(), scope)
            });
        }
        for package in packages {
            builder = builder.package(package.inner.clone());
        }
        for (path, contents) in files {
            builder = builder.file(path, contents);
        }
        for (key, value) in env {
            builder = builder.env(key, value);
        }
        let sandbox = self.context.sdk(async move { builder.await }).await?;
        Ok(Arc::new(SandboxCore::new(
            Arc::clone(&self.context),
            sandbox,
        )))
    }

    pub async fn close(&self) -> Result<(), SdkError> {
        let client = self.inner.clone();
        self.context
            .sdk(async move { client.shutdown().await })
            .await
    }
}

#[derive(Debug, uniffi::Object)]
pub struct PackageCore {
    _context: Arc<RuntimeContext>,
    inner: Package,
}

impl PackageCore {
    fn new(context: Arc<RuntimeContext>, inner: Package) -> Self {
        Self {
            _context: context,
            inner,
        }
    }
}

#[uniffi::export]
impl PackageCore {
    pub fn id(&self) -> String {
        self.inner.id()
    }

    pub fn commands(&self) -> Vec<String> {
        self.inner.commands()
    }

    pub fn entrypoint(&self) -> Option<String> {
        self.inner.entrypoint()
    }

    pub fn command(&self, name: String) -> Result<Arc<CommandRefCore>, SdkError> {
        self.inner
            .command(name)
            .map(|inner| Arc::new(CommandRefCore { inner }))
            .map_err(SdkError::from)
    }
}

#[derive(Debug, uniffi::Object)]
pub struct CommandRefCore {
    inner: CommandRef,
}

#[uniffi::export]
impl CommandRefCore {
    pub fn name(&self) -> String {
        self.inner.name().to_owned()
    }
}

#[derive(Debug, uniffi::Object)]
pub struct SandboxCore {
    context: Arc<RuntimeContext>,
    inner: Sandbox,
}

impl SandboxCore {
    fn new(context: Arc<RuntimeContext>, inner: Sandbox) -> Self {
        Self { context, inner }
    }

    fn configure_command(
        &self,
        mut command: Command,
        args: Vec<String>,
        cwd: Option<String>,
        env: HashMap<String, String>,
    ) -> Arc<CommandCore> {
        command.args(args);
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        for (key, value) in env {
            command.env(key, value);
        }
        Arc::new(CommandCore {
            context: Arc::clone(&self.context),
            inner: command,
        })
    }
}

#[uniffi::export]
impl SandboxCore {
    pub fn command_name(
        &self,
        name: String,
        args: Vec<String>,
        cwd: Option<String>,
        env: HashMap<String, String>,
    ) -> Arc<CommandCore> {
        self.configure_command(self.inner.command(name), args, cwd, env)
    }

    #[allow(clippy::needless_pass_by_value)] // UniFFI object arguments use Arc<T>.
    pub fn command_package(
        &self,
        package: Arc<PackageCore>,
        args: Vec<String>,
        cwd: Option<String>,
        env: HashMap<String, String>,
    ) -> Arc<CommandCore> {
        self.configure_command(self.inner.command(package.inner.clone()), args, cwd, env)
    }

    #[allow(clippy::needless_pass_by_value)] // UniFFI object arguments use Arc<T>.
    pub fn command_ref(
        &self,
        reference: Arc<CommandRefCore>,
        args: Vec<String>,
        cwd: Option<String>,
        env: HashMap<String, String>,
    ) -> Arc<CommandCore> {
        self.configure_command(self.inner.command(reference.inner.clone()), args, cwd, env)
    }

    pub async fn install_package_registry(
        &self,
        specifier: String,
    ) -> Result<Arc<PackageCore>, SdkError> {
        self.install(PackageSource::registry(specifier)).await
    }

    pub async fn install_package_path(&self, path: String) -> Result<Arc<PackageCore>, SdkError> {
        self.install(PackageSource::path(PathBuf::from(path))).await
    }

    pub async fn install_package_bytes(
        &self,
        bytes: Vec<u8>,
    ) -> Result<Arc<PackageCore>, SdkError> {
        self.install(PackageSource::bytes(bytes)).await
    }

    pub async fn install_package_ref(
        &self,
        package: Arc<PackageCore>,
    ) -> Result<Arc<PackageCore>, SdkError> {
        self.install(PackageSource::from(package.inner.clone()))
            .await
    }

    pub fn filesystem(&self) -> Arc<FileSystemCore> {
        Arc::new(FileSystemCore {
            context: Arc::clone(&self.context),
            inner: self.inner.fs().clone(),
        })
    }

    pub fn ports(&self) -> Arc<PortsCore> {
        Arc::new(PortsCore {
            context: Arc::clone(&self.context),
            inner: self.inner.ports(),
        })
    }

    /// Connects to the TCP server a program of the sandbox listens with on `port`, with
    /// no host port.
    pub async fn connect(&self, port: u16) -> Result<Arc<GuestStreamCore>, SdkError> {
        let port = checked_port(port)?;
        let sandbox = self.inner.clone();
        let stream = self
            .context
            .until_dropped(async move { sandbox.connect(port).await })
            .await?;
        Ok(Arc::new(GuestStreamCore::new(
            Arc::clone(&self.context),
            stream,
        )))
    }

    /// Sends one HTTP request to a server a program of the sandbox listens with, on the
    /// port its URL names, and reads the response's body whole.
    pub async fn fetch(&self, request: RouteRequest) -> Result<RouteResponse, SdkError> {
        let request = routes::request(request)?;
        let sandbox = self.inner.clone();
        self.context
            .until_dropped(async move {
                let response = sandbox.fetch(request).await?;
                routes::fetched(response, wasmer_sdk::net::BodyRoom::BODY).await
            })
            .await
    }

    pub async fn close(&self) -> Result<(), SdkError> {
        let sandbox = self.inner.clone();
        self.context.sdk(async move { sandbox.close().await }).await
    }
}

impl SandboxCore {
    async fn install(&self, source: PackageSource) -> Result<Arc<PackageCore>, SdkError> {
        let sandbox = self.inner.clone();
        let package = self
            .context
            .sdk(async move { sandbox.install_package(source).await })
            .await?;
        Ok(Arc::new(PackageCore::new(
            Arc::clone(&self.context),
            package,
        )))
    }
}

#[derive(Debug, uniffi::Object)]
pub struct CommandCore {
    context: Arc<RuntimeContext>,
    inner: Command,
}

#[uniffi::export]
impl CommandCore {
    pub async fn run(&self, options: RunOptions) -> Result<ProcessOutput, SdkError> {
        let mut command = self.inner.clone();
        apply_common_options(&mut command, options.timeout_ms, options.output_bytes)?;
        if let Some(input) = options.input {
            command.input(input);
        }
        let output = self
            .context
            .sdk(async move { command.output().await })
            .await?;
        Ok(output.into())
    }

    pub async fn spawn(&self, options: SpawnOptions) -> Result<Arc<ProcessCore>, SdkError> {
        let mut command = self.inner.clone();
        apply_common_options(&mut command, options.timeout_ms, options.output_bytes)?;
        command
            .stdin(options.stdin.into())
            .stdout(options.stdout.into())
            .stderr(options.stderr.into());
        let mut process = self
            .context
            .sdk(async move { command.spawn().await })
            .await?;
        let handle = process.handle();
        let stdin = process.take_stdin();
        let stdout = process.take_stdout();
        let stderr = process.take_stderr();
        Ok(Arc::new(ProcessCore {
            context: Arc::clone(&self.context),
            id: process.id(),
            handle,
            process: Arc::new(tokio::sync::Mutex::new(process)),
            stdin: Arc::new(tokio::sync::Mutex::new(stdin)),
            stdout: OutputStream::new(stdout),
            stderr: OutputStream::new(stderr),
            has_stdin: options.stdin == InputMode::Pipe,
            has_stdout: options.stdout == OutputMode::Pipe,
            has_stderr: options.stderr == OutputMode::Pipe,
        }))
    }
}

#[derive(Debug, uniffi::Object)]
pub struct ProcessCore {
    context: Arc<RuntimeContext>,
    id: u32,
    handle: ProcessHandle,
    process: Arc<tokio::sync::Mutex<Process>>,
    stdin: Arc<tokio::sync::Mutex<Option<ProcessStdin>>>,
    stdout: OutputStream<ProcessStdout>,
    stderr: OutputStream<ProcessStderr>,
    has_stdin: bool,
    has_stdout: bool,
    has_stderr: bool,
}

#[uniffi::export]
impl ProcessCore {
    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn has_stdin(&self) -> bool {
        self.has_stdin
    }

    pub fn has_stdout(&self) -> bool {
        self.has_stdout
    }

    pub fn has_stderr(&self) -> bool {
        self.has_stderr
    }

    pub async fn write_stdin(&self, bytes: Vec<u8>) -> Result<(), SdkError> {
        let stdin = Arc::clone(&self.stdin);
        self.context
            .io(async move {
                let mut stdin = stdin.lock().await;
                let writer = stdin
                    .as_mut()
                    .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::BrokenPipe))?;
                writer.write_all(&bytes).await
            })
            .await
    }

    pub async fn close_stdin(&self) -> Result<(), SdkError> {
        let stdin = Arc::clone(&self.stdin);
        self.context
            .io(async move {
                let mut stdin = stdin.lock().await.take();
                if let Some(writer) = stdin.as_mut() {
                    writer.shutdown().await?;
                }
                Ok(())
            })
            .await
    }

    /// Reads what the process wrote to `stdout` next, `max_bytes` at most. `None` at the
    /// end of what it writes.
    ///
    /// A call that is cancelled once it has the bytes loses them. A caller that cancels
    /// its reads uses [`Self::fill_stdout`] and [`Self::take_stdout`], which lose none.
    pub async fn read_stdout(&self, max_bytes: u64) -> Result<Option<Vec<u8>>, SdkError> {
        self.stdout.read(&self.context, max_bytes).await
    }

    /// Reads what the process wrote to `stdout` next, `max_bytes` at most, and keeps it
    /// for [`Self::take_stdout`]. `false` at the end of what it writes.
    pub async fn fill_stdout(&self, max_bytes: u64) -> Result<bool, SdkError> {
        self.stdout.fill(&self.context, max_bytes).await
    }

    /// The bytes [`Self::fill_stdout`] kept, once. `None` when another call took them.
    pub fn take_stdout(&self) -> Option<Vec<u8>> {
        self.stdout.take()
    }

    /// [`Self::read_stdout`], of `stderr`.
    pub async fn read_stderr(&self, max_bytes: u64) -> Result<Option<Vec<u8>>, SdkError> {
        self.stderr.read(&self.context, max_bytes).await
    }

    /// [`Self::fill_stdout`], of `stderr`.
    pub async fn fill_stderr(&self, max_bytes: u64) -> Result<bool, SdkError> {
        self.stderr.fill(&self.context, max_bytes).await
    }

    /// [`Self::take_stdout`], of `stderr`.
    pub fn take_stderr(&self) -> Option<Vec<u8>> {
        self.stderr.take()
    }

    pub async fn wait(&self) -> Result<ProcessOutput, SdkError> {
        let process = Arc::clone(&self.process);
        self.context
            .sdk(async move { process.lock().await.wait().await })
            .await
            .map(ProcessOutput::from)
    }

    pub async fn terminate(&self, grace_ms: u64) -> Result<(), SdkError> {
        let handle = self.handle.clone();
        self.context
            .sdk(async move {
                handle.terminate(Duration::from_millis(grace_ms)).await;
                Ok(())
            })
            .await
    }

    pub fn kill(&self) {
        self.handle.kill();
    }
}

#[derive(Debug, uniffi::Object)]
pub struct FileSystemCore {
    context: Arc<RuntimeContext>,
    inner: SandboxFileSystem,
}

#[uniffi::export]
impl FileSystemCore {
    pub async fn write(&self, path: String, bytes: Vec<u8>) -> Result<(), SdkError> {
        let filesystem = self.inner.clone();
        self.context
            .sdk(async move { filesystem.write(path, bytes).await })
            .await
    }

    pub async fn read(&self, path: String) -> Result<Vec<u8>, SdkError> {
        let filesystem = self.inner.clone();
        self.context
            .sdk(async move { filesystem.read(path).await })
            .await
    }

    pub async fn mkdir(&self, path: String, recursive: bool) -> Result<(), SdkError> {
        let filesystem = self.inner.clone();
        self.context
            .sdk(async move {
                if recursive {
                    filesystem.create_dir_all(path)
                } else {
                    filesystem.create_dir(path)
                }
            })
            .await
    }

    pub async fn read_dir(&self, path: String) -> Result<Vec<DirectoryEntry>, SdkError> {
        let filesystem = self.inner.clone();
        let entries = self
            .context
            .sdk(async move { filesystem.read_dir(path) })
            .await?;
        Ok(entries
            .into_iter()
            .map(|entry| DirectoryEntry {
                name: entry.name,
                kind: entry.metadata.file_type.into(),
                size: entry.metadata.len,
            })
            .collect())
    }

    pub async fn stat(&self, path: String) -> Result<FileStat, SdkError> {
        let filesystem = self.inner.clone();
        let metadata = self
            .context
            .sdk(async move { filesystem.stat(path) })
            .await?;
        Ok(FileStat {
            kind: metadata.file_type.into(),
            size: metadata.len,
        })
    }

    pub async fn remove(&self, path: String, recursive: bool) -> Result<(), SdkError> {
        let filesystem = self.inner.clone();
        self.context
            .sdk(async move { filesystem.remove(path, recursive) })
            .await
    }

    pub async fn rename(&self, from: String, to: String) -> Result<(), SdkError> {
        let filesystem = self.inner.clone();
        self.context
            .sdk(async move { filesystem.rename(from, to).await })
            .await
    }
}

#[derive(Debug, uniffi::Object)]
pub struct PortsCore {
    context: Arc<RuntimeContext>,
    inner: wasmer_sdk::Ports,
}

#[uniffi::export]
impl PortsCore {
    pub async fn wait(&self, port: u16, timeout_ms: u64) -> Result<(), SdkError> {
        let port = checked_port(port)?;
        let ports = self.inner.clone();
        self.context
            .sdk(async move { ports.wait(port, Duration::from_millis(timeout_ms)).await })
            .await
    }
}

/// A process's `stdout` or `stderr`, read in the two calls [`read_stream`] is for.
#[derive(Debug)]
struct OutputStream<S> {
    stream: Arc<tokio::sync::Mutex<Option<S>>>,
    /// What was read off the stream for a caller that has not taken it yet.
    kept: Arc<std::sync::Mutex<Option<Vec<u8>>>>,
}

impl<S> OutputStream<S>
where
    S: tokio::io::AsyncRead + Send + Unpin + 'static,
{
    fn new(stream: Option<S>) -> Self {
        Self {
            stream: Arc::new(tokio::sync::Mutex::new(stream)),
            kept: Arc::default(),
        }
    }

    /// Reads into what is kept. The read ends when the call is dropped, so one that is
    /// cancelled while it waits takes nothing of what the process writes next.
    async fn fill(&self, context: &RuntimeContext, max_bytes: u64) -> Result<bool, SdkError> {
        let max_bytes = checked_read_size(max_bytes)?;
        let (stream, kept) = (Arc::clone(&self.stream), Arc::clone(&self.kept));
        context
            .until_dropped(async move { read_stream(&stream, &kept, max_bytes).await })
            .await
    }

    fn take(&self) -> Option<Vec<u8>> {
        self.kept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// The two calls in one. Another call may take what this one kept: it reads again.
    async fn read(
        &self,
        context: &RuntimeContext,
        max_bytes: u64,
    ) -> Result<Option<Vec<u8>>, SdkError> {
        while self.fill(context, max_bytes).await? {
            if let Some(bytes) = self.take() {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}

/// Reads what `stream` gives next, `max_bytes` at most, and keeps it in `kept` for the
/// call that takes it. `false` at the end of the stream.
///
/// A read is two calls because the other language can cancel a call that has read
/// already, and the bytes of a result nobody takes are lost. Kept, they are the next
/// read's: it finds them and reads no more.
pub(crate) async fn read_stream<S>(
    stream: &tokio::sync::Mutex<Option<S>>,
    kept: &std::sync::Mutex<Option<Vec<u8>>>,
    max_bytes: usize,
) -> std::io::Result<bool>
where
    S: tokio::io::AsyncRead + Unpin,
{
    // One read at a time, and none while an earlier one's bytes wait.
    let mut stream = stream.lock().await;
    if kept
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_some()
    {
        return Ok(true);
    }
    let Some(reader) = stream.as_mut() else {
        return Ok(false);
    };
    // Read into the room it has, which is not cleared first.
    let mut bytes = Vec::with_capacity(max_bytes);
    let length = (&mut *reader)
        .take(max_bytes as u64)
        .read_buf(&mut bytes)
        .await?;
    if length == 0 {
        stream.take();
        return Ok(false);
    }
    bytes.truncate(length);
    *kept.lock().unwrap_or_else(PoisonError::into_inner) = Some(bytes);
    Ok(true)
}

fn apply_common_options(
    command: &mut Command,
    timeout_ms: Option<u64>,
    output_bytes: Option<u64>,
) -> Result<(), SdkError> {
    if let Some(timeout_ms) = timeout_ms {
        command.timeout(Duration::from_millis(timeout_ms));
    }
    if let Some(output_bytes) = output_bytes {
        command.output_bytes(checked_usize("output_bytes", output_bytes)?);
    }
    Ok(())
}

fn checked_usize(name: &str, value: u64) -> Result<usize, SdkError> {
    usize::try_from(value).map_err(|_| {
        SdkError::invalid_argument(format!("`{name}` exceeds this target's addressable size"))
    })
}

/// A port a server can listen on.
fn checked_port(port: u16) -> Result<u16, SdkError> {
    if port == 0 {
        return Err(SdkError::invalid_argument(
            "`port` must be between 1 and 65535",
        ));
    }
    Ok(port)
}

fn checked_read_size(value: u64) -> Result<usize, SdkError> {
    if value == 0 {
        return Err(SdkError::invalid_argument(
            "`max_bytes` must be greater than zero",
        ));
    }
    checked_usize("max_bytes", value)
}

/// The SDK's description of the network that leaves at `exit` through `layers`.
fn network_description(exit: NetworkExit, layers: Vec<NetworkLayer>) -> Network {
    let exit = match exit {
        NetworkExit::Disabled => NetworkPolicy::Disabled.into(),
        NetworkExit::Host => Network::host(),
        NetworkExit::Offline => Network::offline(),
    };
    layers.into_iter().fold(exit, |network, layer| match layer {
        NetworkLayer::Policy { lists, functions } => {
            network.policy(policy::policy(lists, functions))
        }
        NetworkLayer::Routes { routes } => routes::routed(network, routes),
    })
}

impl From<InputMode> for Stdio {
    fn from(value: InputMode) -> Self {
        match value {
            InputMode::Closed => Self::Null,
            InputMode::Pipe => Self::Piped,
        }
    }
}

impl From<OutputMode> for Stdio {
    fn from(value: OutputMode) -> Self {
        match value {
            OutputMode::Pipe => Self::Piped,
            OutputMode::Capture => Self::Capture,
            OutputMode::Discard => Self::Null,
        }
    }
}

impl From<Output> for ProcessOutput {
    fn from(output: Output) -> Self {
        Self {
            exit_code: output.status.code(),
            reason: match output.reason {
                ExitReason::Exited => ProcessExitReason::Exited,
                ExitReason::Terminated => ProcessExitReason::Terminated,
                ExitReason::TimedOut => ProcessExitReason::Timeout,
                _ => ProcessExitReason::Unknown,
            },
            stdout: output.stdout.bytes().to_vec(),
            stderr: output.stderr.bytes().to_vec(),
            stdout_truncated: output.stdout.truncated(),
            stderr_truncated: output.stderr.truncated(),
        }
    }
}

impl From<FileType> for FileKind {
    fn from(value: FileType) -> Self {
        match value {
            FileType::File => Self::File,
            FileType::Directory => Self::Directory,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, HashMap},
        path::{Path, PathBuf},
        sync::{Arc, Mutex},
        time::SystemTime,
    };

    use tempfile::TempDir;

    use super::{
        AutoPublishMode, ClientOptions, ConnectAnswer, ConnectHandler, ConnectReply, HttpHeader,
        NetworkExit, NetworkLayer, NetworkOptions, PackageLoadSource, PolicyConnection,
        PolicyFunctions, PolicyLists, PolicyQuestion, PublishedPort, ResolveAnswer, ResolveHandler,
        ResolveReply, Route, RouteHandler, RouteReply, RouteRequest, RouteResponse, RouteTarget,
        RunOptions, SdkError, SniffProtocol, SniffedPort, WasmerCore,
    };

    #[test]
    fn a_read_takes_at_most_its_bytes_and_keeps_them_for_the_next_call() {
        let stream = tokio::sync::Mutex::new(Some(&b"hello"[..]));
        let kept = Mutex::new(None);
        futures::executor::block_on(async {
            assert!(super::read_stream(&stream, &kept, 3).await.unwrap());
            // Bytes nobody took are the next read's, which reads no more.
            assert!(super::read_stream(&stream, &kept, 3).await.unwrap());
            assert_eq!(kept.lock().unwrap().take().unwrap(), b"hel");
            assert!(super::read_stream(&stream, &kept, 64).await.unwrap());
            assert_eq!(kept.lock().unwrap().take().unwrap(), b"lo");
            assert!(!super::read_stream(&stream, &kept, 64).await.unwrap());
            assert!(stream.lock().await.is_none());
        });
    }

    fn network(exit: NetworkExit) -> NetworkOptions {
        NetworkOptions {
            exit,
            layers: Vec::new(),
            publish: Vec::new(),
            auto_publish: AutoPublishMode::Off,
        }
    }

    #[test]
    fn a_network_that_cannot_be_built_fails_sandbox_creation() {
        let state = TempDir::new().expect("create cache fixture");
        let options = ClientOptions {
            cache_root: Some(state.path().join(".wasmer").display().to_string()),
            output_bytes: None,
        };
        let refused = [
            (
                NetworkOptions {
                    layers: vec![NetworkLayer::Policy {
                        lists: PolicyLists {
                            allow: Some(vec!["example.org:http".to_owned()]),
                            deny: Vec::new(),
                        },
                        functions: PolicyFunctions::default(),
                    }],
                    ..network(NetworkExit::Host)
                },
                "`example.org:http` is not a pattern",
            ),
            (
                NetworkOptions {
                    layers: vec![NetworkLayer::Routes {
                        routes: vec![Route {
                            host: "api.local".to_owned(),
                            target: RouteTarget::Url {
                                url: "ftp://files.example".to_owned(),
                            },
                        }],
                    }],
                    ..network(NetworkExit::Host)
                },
                "`ftp://files.example` is not a URL to route `api.local` to",
            ),
            (
                NetworkOptions {
                    publish: vec![PublishedPort {
                        host: "localhost".to_owned(),
                        guest_port: 80,
                        udp: false,
                    }],
                    ..network(NetworkExit::Host)
                },
                "`localhost` is not a host address",
            ),
            (
                NetworkOptions {
                    auto_publish: AutoPublishMode::Same,
                    ..network(NetworkExit::Offline)
                },
                "auto-publishing needs the `host()` network",
            ),
        ];
        futures::executor::block_on(async {
            let client = WasmerCore::new(options).expect("create UniFFI client");
            for (network, expected) in refused {
                let created = client
                    .create_sandbox_with_network(
                        Vec::new(),
                        HashMap::new(),
                        HashMap::new(),
                        network,
                    )
                    .await;
                let Err(SdkError::Failure { code, message }) = created else {
                    panic!("a sandbox was created on a network that cannot be built");
                };
                assert_eq!(code, "INVALID_ARGUMENT", "{message}");
                assert!(message.contains(expected), "{message}");
            }
            let offline = NetworkOptions {
                layers: vec![NetworkLayer::Policy {
                    lists: PolicyLists {
                        allow: None,
                        deny: vec!["private".to_owned()],
                    },
                    functions: PolicyFunctions::default(),
                }],
                ..network(NetworkExit::Offline)
            };
            let sandbox = client
                .create_sandbox_with_network(Vec::new(), HashMap::new(), HashMap::new(), offline)
                .await
                .expect("create an offline sandbox");
            sandbox.close().await.expect("close sandbox");
            client.close().await.expect("close client");
        });
    }

    /// Answers each request at once with what it was asked.
    struct Echo;

    impl RouteHandler for Echo {
        fn start(&self, request: RouteRequest, reply: Arc<RouteReply>) -> u64 {
            let body = format!(
                "{} {} with {}",
                request.method,
                request.url,
                String::from_utf8_lossy(&request.body)
            );
            reply.respond(RouteResponse {
                status: 200,
                headers: vec![HttpHeader {
                    name: "x-route".to_owned(),
                    value: "function".to_owned(),
                }],
                body: body.into_bytes(),
            });
            0
        }

        fn cancel(&self, _: u64) {}
    }

    #[cfg(unix)]
    #[test]
    fn a_route_answers_a_guest_with_a_function_of_the_other_language() {
        let state = TempDir::new().expect("create cache fixture");
        let options = ClientOptions {
            cache_root: Some(state.path().join(".wasmer").display().to_string()),
            output_bytes: None,
        };
        let guest = include_str!("../../native/tests/fixtures/http-post.wat");
        let routed = NetworkOptions {
            layers: vec![NetworkLayer::Routes {
                routes: vec![Route {
                    host: "api.local".to_owned(),
                    target: RouteTarget::Handler {
                        handler: Arc::new(Echo),
                    },
                }],
            }],
            ..network(NetworkExit::Offline)
        };
        futures::executor::block_on(async {
            let client = WasmerCore::new(options).expect("create UniFFI client");
            let source = PackageLoadSource::Bytes {
                bytes: wat::parse_str(guest).expect("compile the guest"),
            };
            let package = client
                .load_packages(vec![source], None, None)
                .await
                .expect("load the guest")
                .remove(0);
            let sandbox = client
                .create_sandbox_with_network(
                    vec![Arc::clone(&package)],
                    HashMap::new(),
                    HashMap::new(),
                    routed,
                )
                .await
                .expect("create a sandbox with a route");
            let output = sandbox
                .command_package(package, Vec::new(), None, HashMap::new())
                .run(RunOptions {
                    input: None,
                    timeout_ms: Some(30_000),
                    output_bytes: None,
                })
                .await
                .expect("run the guest");
            let printed = String::from_utf8_lossy(&output.stdout);
            assert_eq!(output.exit_code, 0, "{printed}");
            assert!(printed.starts_with("HTTP/1.1 200 OK\r\n"), "{printed}");
            assert!(printed.contains("\r\nx-route: function\r\n"), "{printed}");
            assert!(
                printed.ends_with("\r\n\r\nPOST http://api.local/echo?x=1 with hello"),
                "{printed}"
            );
            sandbox.close().await.expect("close sandbox");
            client.close().await.expect("close client");
        });
    }

    /// Answers each question and connection at once, and keeps what it was asked.
    #[derive(Default)]
    struct Decides {
        /// The word on a connection. Without one, a question is refused.
        connections: Option<ConnectAnswer>,
        asked: Mutex<Vec<String>>,
    }

    impl ResolveHandler for Decides {
        fn start(&self, question: PolicyQuestion, reply: Arc<ResolveReply>) -> u64 {
            self.asked.lock().unwrap().push(question.name);
            reply.answer(match self.connections {
                Some(_) => ResolveAnswer::Pass,
                None => ResolveAnswer::Refuse,
            });
            0
        }

        fn cancel(&self, _: u64) {}
    }

    impl ConnectHandler for Decides {
        fn start(&self, connection: PolicyConnection, reply: Arc<ConnectReply>) -> u64 {
            self.asked.lock().unwrap().push(format!(
                "{} {} for {:?} by {:?}",
                connection.transport, connection.port, connection.name, connection.name_source
            ));
            reply.answer(self.connections.clone().unwrap_or(ConnectAnswer::Refuse));
            0
        }

        fn cancel(&self, _: u64) {}
    }

    #[cfg(unix)]
    #[test]
    fn a_policy_asks_the_functions_of_the_other_language() {
        let state = TempDir::new().expect("create cache fixture");
        let options = ClientOptions {
            cache_root: Some(state.path().join(".wasmer").display().to_string()),
            output_bytes: None,
        };
        let guest = include_str!("../../native/tests/fixtures/http-post.wat");
        // The policy is around the route, so it is asked about the routed name and about
        // the connection to the address the route answers the name with.
        let network = |decides: &Arc<Decides>, sniff| NetworkOptions {
            layers: vec![
                NetworkLayer::Routes {
                    routes: vec![Route {
                        host: "api.local".to_owned(),
                        target: RouteTarget::Handler {
                            handler: Arc::new(Echo),
                        },
                    }],
                },
                NetworkLayer::Policy {
                    lists: PolicyLists {
                        allow: Some(Vec::new()),
                        deny: Vec::new(),
                    },
                    functions: PolicyFunctions {
                        resolve: Some(decides.clone()),
                        connect: Some(decides.clone()),
                        timeout_ms: Some(30_000),
                        sniff,
                    },
                },
            ],
            ..network(NetworkExit::Offline)
        };
        let question = "api.local".to_owned();
        let connection =
            |source: &str| format!(r#"tcp 80 for Some("api.local") by Some("{source}")"#);
        let asked = |source: &str| vec![question.clone(), connection(source)];
        let http = SniffedPort {
            port: 80,
            protocol: SniffProtocol::Http,
        };
        // The guest exits with 0, with the code of the DNS answer (REFUSED is 5), or with
        // the errno of the call that failed. Its request names its host on port 80, which
        // is sniffed unless the policy says, and a connection that was held for its name
        // is open when it is refused: it is reset (ECONNRESET is 104), where the guest's
        // `connect` fails otherwise (EPERM is 1).
        let decided = [
            (None, Some(ConnectAnswer::Pass), 0, asked("http")),
            (
                Some(vec![http]),
                Some(ConnectAnswer::Refuse),
                104,
                asked("http"),
            ),
            (Some(Vec::new()), Some(ConnectAnswer::Pass), 0, asked("dns")),
            (
                Some(Vec::new()),
                Some(ConnectAnswer::Refuse),
                1,
                asked("dns"),
            ),
            (None, None, 5, vec![question.clone()]),
        ];
        futures::executor::block_on(async {
            let client = WasmerCore::new(options).expect("create UniFFI client");
            let source = PackageLoadSource::Bytes {
                bytes: wat::parse_str(guest).expect("compile the guest"),
            };
            let package = client
                .load_packages(vec![source], None, None)
                .await
                .expect("load the guest")
                .remove(0);
            for (sniff, connections, code, asked) in decided {
                let decides = Arc::new(Decides {
                    connections,
                    asked: Mutex::default(),
                });
                let sandbox = client
                    .create_sandbox_with_network(
                        vec![Arc::clone(&package)],
                        HashMap::new(),
                        HashMap::new(),
                        network(&decides, sniff),
                    )
                    .await
                    .expect("create a sandbox with a policy");
                let output = sandbox
                    .command_package(Arc::clone(&package), Vec::new(), None, HashMap::new())
                    .run(RunOptions {
                        input: None,
                        timeout_ms: Some(30_000),
                        output_bytes: None,
                    })
                    .await
                    .expect("run the guest");
                let printed = String::from_utf8_lossy(&output.stdout);
                assert_eq!(output.exit_code, code, "{printed}");
                assert_eq!(*decides.asked.lock().unwrap(), asked);
                sandbox.close().await.expect("close sandbox");
            }
            client.close().await.expect("close client");
        });
    }

    #[test]
    fn uniffi_clients_reuse_the_native_compilation_cache() {
        let fixture = TempDir::new().expect("create package fixture");
        write_package(fixture.path());
        let state = TempDir::new().expect("create cache fixture");
        let options = ClientOptions {
            cache_root: Some(state.path().join(".wasmer").display().to_string()),
            output_bytes: None,
        };

        run_fixture(&options, fixture.path());
        let compiled = state.path().join(".wasmer/cache-v1/compiled");
        let first_artifacts = artifact_timestamps(&compiled);
        assert!(
            !first_artifacts.is_empty(),
            "the UniFFI client should persist native compilation artifacts"
        );

        std::thread::sleep(std::time::Duration::from_millis(25));
        run_fixture(&options, fixture.path());
        assert_eq!(
            artifact_timestamps(&compiled),
            first_artifacts,
            "a fresh UniFFI client should deserialize without rewriting the artifact"
        );
    }

    fn run_fixture(options: &ClientOptions, package_path: &Path) {
        futures::executor::block_on(async {
            let client = WasmerCore::new(options.clone()).expect("create UniFFI client");
            let package = client
                .load_package_path(package_path.display().to_string())
                .await
                .expect("load local package");
            let sandbox = client
                .create_sandbox_with_network(
                    vec![Arc::clone(&package)],
                    HashMap::new(),
                    HashMap::new(),
                    network(NetworkExit::Disabled),
                )
                .await
                .expect("create sandbox");
            let command = sandbox.command_package(package, Vec::new(), None, HashMap::new());
            let output = command
                .run(RunOptions {
                    input: None,
                    timeout_ms: None,
                    output_bytes: None,
                })
                .await
                .expect("run fixture");
            assert_eq!(output.exit_code, 0);
            sandbox.close().await.expect("close sandbox");
            client.close().await.expect("close client");
        });
    }

    fn write_package(directory: &Path) {
        let manifest = r#"
[package]
name = "sdk-test/uniffi-cache"
version = "1.0.0"
description = "UniFFI cache fixture"
entrypoint = "fixture"

[[module]]
name = "fixture"
source = "fixture.wasm"
abi = "wasi"

[[command]]
name = "fixture"
module = "fixture"
"#;
        std::fs::write(directory.join("wasmer.toml"), manifest).expect("write manifest");
        std::fs::write(
            directory.join("fixture.wasm"),
            wat::parse_str("(module (memory (export \"memory\") 1) (func (export \"_start\")))")
                .expect("compile fixture"),
        )
        .expect("write fixture");
    }

    fn artifact_timestamps(root: &Path) -> BTreeMap<PathBuf, SystemTime> {
        let mut artifacts = BTreeMap::new();
        collect_artifact_timestamps(root, root, &mut artifacts);
        artifacts
    }

    fn collect_artifact_timestamps(
        root: &Path,
        directory: &Path,
        artifacts: &mut BTreeMap<PathBuf, SystemTime>,
    ) {
        for entry in std::fs::read_dir(directory).expect("read compiled cache") {
            let entry = entry.expect("read compiled-cache entry");
            let path = entry.path();
            if path.is_dir() {
                collect_artifact_timestamps(root, &path, artifacts);
            } else {
                let relative = path
                    .strip_prefix(root)
                    .expect("artifact is inside the cache")
                    .to_path_buf();
                let modified = entry
                    .metadata()
                    .expect("read artifact metadata")
                    .modified()
                    .expect("read artifact timestamp");
                artifacts.insert(relative, modified);
            }
        }
    }
}
