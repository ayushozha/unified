use crate::{
    CommandSelector, Error, Package, Process, ProcessExitError, ProcessStderr, ProcessStdin,
    ProcessStdout, Result, Sandbox,
    capture::CaptureHandle,
    fs::validate_guest_path,
    runner::{Launch, Program, Started, Streams},
    stream::{PipeReader, PipeWriter, bounded_pipe},
    terminal::TerminalOptions,
};
use bytes::Bytes;
use std::{
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, ReadBuf};
use wlk_host::{ByteSink, ByteSource, LocalFuture};

/// Live stdio configuration for [`Command::spawn`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stdio {
    /// A bounded live pipe. The application must read it; an unread pipe
    /// intentionally backpressures the guest.
    Piped,
    /// Bounded diagnostic retention with no live stream. The guest never
    /// blocks, and the retained bytes appear in the completed [`Output`].
    Capture,
    /// Discard the stream entirely.
    Null,
    /// The host process's own stream, as a subprocess inherits it (native clients).
    /// Nothing of it is captured or piped.
    Inherit,
}

/// Why a completed process stopped executing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ExitReason {
    /// The guest exited on its own; the exit status is authoritative.
    Exited,
    /// The application terminated or killed the process through the SDK.
    Terminated,
    /// The command deadline elapsed and the SDK stopped the process.
    TimedOut,
}

impl ExitReason {
    /// The stable cross-language string for this reason.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exited => "exited",
            Self::Terminated => "terminated",
            Self::TimedOut => "timeout",
        }
    }
}

/// A module to run itself, instead of a package command or guest file.
#[derive(Clone)]
#[cfg_attr(not(feature = "wasix"), allow(dead_code))]
pub(crate) enum SuppliedModule {
    Wasm(Bytes),
    /// Boxed: with the JavaScript engine a module is far larger than the other variant.
    Compiled(wasmer::Engine, Box<wasmer::Module>),
}
impl std::fmt::Debug for SuppliedModule {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Wasm(_) => "Wasm",
            Self::Compiled(..) => "Compiled",
        })
    }
}

/// A subprocess-style command builder bound to a sandbox.
#[derive(Clone, Debug)]
pub struct Command {
    pub(crate) sandbox: Sandbox,
    pub(crate) selector: CommandSelector,
    pub(crate) args: Vec<String>,
    /// In the order set; a later value for a name replaces the earlier one.
    pub(crate) env: Vec<(String, String)>,
    pub(crate) current_dir: Option<PathBuf>,
    pub(crate) default_dir: Option<PathBuf>,
    pub(crate) arg0: Option<String>,
    pub(crate) host_console: bool,
    pub(crate) module: Option<SuppliedModule>,
    pub(crate) input: Bytes,
    pub(crate) output_bytes: Option<usize>,
    pub(crate) timeout: Option<Duration>,
    pub(crate) stdin: Stdio,
    pub(crate) stdout: Stdio,
    pub(crate) stderr: Stdio,
    pub(crate) stream_bytes: usize,
    pub(crate) terminal: Option<TerminalOptions>,
}

impl Command {
    /// A command running `module` as `name`.
    pub(crate) fn module(sandbox: Sandbox, name: String, module: SuppliedModule) -> Self {
        let mut command = Self::new(sandbox, CommandSelector::Name(name));
        command.module = Some(module);
        command
    }

    pub(crate) fn new(sandbox: Sandbox, selector: CommandSelector) -> Self {
        Self {
            sandbox,
            selector,
            args: Vec::new(),
            env: Vec::new(),
            current_dir: None,
            default_dir: None,
            arg0: None,
            host_console: false,
            module: None,
            input: Bytes::new(),
            output_bytes: None,
            timeout: None,
            stdin: Stdio::Null,
            stdout: Stdio::Piped,
            stderr: Stdio::Piped,
            stream_bytes: 64 * 1024,
            terminal: None,
        }
    }

    pub fn arg(&mut self, argument: impl Into<String>) -> &mut Self {
        self.args.push(argument.into());
        self
    }

    pub fn args<I, S>(&mut self, arguments: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(arguments.into_iter().map(Into::into));
        self
    }

    pub fn env(&mut self, key: impl Into<String>, value: impl Into<String>) -> &mut Self {
        let key = key.into();
        self.env.retain(|(existing, _)| *existing != key);
        self.env.push((key, value.into()));
        self
    }

    /// The directory the process starts in. Without one, it starts in the command's
    /// `cwd` annotation, else in [`Self::default_dir`], else in `/workspace` (`/` in a
    /// sandbox without one).
    pub fn current_dir(&mut self, path: impl Into<PathBuf>) -> &mut Self {
        self.current_dir = Some(path.into());
        self
    }

    /// The directory the process starts in when neither [`Self::current_dir`] nor the
    /// command's `cwd` annotation names one.
    pub fn default_dir(&mut self, path: impl Into<PathBuf>) -> &mut Self {
        self.default_dir = Some(path.into());
        self
    }

    /// The process's argv[0], instead of the command's name (or its `exec_name`).
    pub fn arg0(&mut self, name: impl Into<String>) -> &mut Self {
        self.arg0 = Some(name.into());
        self
    }

    /// With [`Stdio::Inherit`] stdin on a terminal, make that terminal the guest's
    /// console: its line discipline, job control and window size, as on Linux (native
    /// clients on Unix). The caller puts the terminal in raw mode while the process runs,
    /// and forwards window changes with [`Process::resize_terminal`]. Off by default, and
    /// a no-op when stdin is not a terminal.
    pub fn host_console(&mut self, enabled: bool) -> &mut Self {
        self.host_console = enabled;
        self
    }

    /// Provide finite stdin. EOF is delivered after these bytes.
    pub fn input(&mut self, input: impl Into<Bytes>) -> &mut Self {
        self.input = input.into();
        self
    }

    /// Override the client-wide retention bound for each output stream.
    pub fn output_bytes(&mut self, bytes: usize) -> &mut Self {
        self.output_bytes = Some(bytes);
        self
    }

    /// Stop the process once `duration` elapses.
    ///
    /// The deadline starts when the process spawns. An expired process is
    /// killed and completes with [`ExitReason::TimedOut`]; its bounded
    /// diagnostics remain available in the [`Output`].
    pub fn timeout(&mut self, duration: Duration) -> &mut Self {
        self.timeout = Some(duration);
        self
    }

    /// Configure live stdin for [`Self::spawn`].
    pub fn stdin(&mut self, mode: Stdio) -> &mut Self {
        self.stdin = mode;
        self
    }

    /// Configure live stdout for [`Self::spawn`].
    pub fn stdout(&mut self, mode: Stdio) -> &mut Self {
        self.stdout = mode;
        self
    }

    /// Configure live stderr for [`Self::spawn`].
    pub fn stderr(&mut self, mode: Stdio) -> &mut Self {
        self.stderr = mode;
        self
    }

    /// Set each live stream's bounded queue capacity.
    pub fn stream_bytes(&mut self, bytes: usize) -> &mut Self {
        self.stream_bytes = bytes.max(1);
        self
    }

    /// Attach an interactive terminal to this command and its child process tree.
    ///
    /// Terminal mode provides piped stdin/stdout/stderr, canonical input and
    /// echo, terminal detection, and process-controlled raw/canonical mode.
    pub fn terminal(&mut self, options: TerminalOptions) -> &mut Self {
        self.terminal = Some(options);
        self
    }

    /// Run to completion, capture bounded output, and require success.
    ///
    /// Use [`Self::output`] when a non-zero exit, termination, or timeout is
    /// expected and should be inspected as an [`Output`] instead.
    ///
    /// # Errors
    ///
    /// Returns [`ProcessExitError`] when the process does not exit normally
    /// with status zero. Resolution, startup, execution, and I/O failures are
    /// returned unchanged.
    pub async fn run(&mut self) -> Result<Output> {
        self.output().await?.check()
    }

    /// Run to completion and capture bounded stdout and stderr.
    ///
    /// Unlike [`Self::run`], this method returns unsuccessful process outcomes
    /// as data so callers can inspect their status, reason, and diagnostics.
    ///
    /// # Errors
    ///
    /// Returns an error if the sandbox is closed, command selection fails,
    /// stdin cannot be delivered, or the guest cannot be started or executed.
    pub async fn output(&mut self) -> Result<Output> {
        let mut command = self.clone();
        command.stdin = if command.input.is_empty() {
            Stdio::Null
        } else {
            Stdio::Piped
        };
        command.stdout = Stdio::Capture;
        command.stderr = Stdio::Capture;

        let input = command.input.clone();
        let mut process = Box::pin(command.spawn()).await?;
        let stdin = process.take_stdin();
        let input_owner = process.handle();

        let feed_stdin = async move {
            if let Some(mut stdin) = stdin {
                if let Err(error) = tolerate_early_exit(stdin.write_all(&input).await) {
                    input_owner.kill();
                    return Err(error);
                }
                if let Err(error) = tolerate_early_exit(stdin.shutdown().await) {
                    input_owner.kill();
                    return Err(error);
                }
            }
            Ok::<(), std::io::Error>(())
        };
        let (input_result, output) =
            Box::pin(async move { tokio::join!(feed_stdin, process.wait()) }).await;
        input_result?;
        output
    }

    /// Spawn a live process with bounded streams and diagnostic retention.
    ///
    /// Stdin defaults to [`Stdio::Null`]; stdout and stderr default to
    /// [`Stdio::Piped`]. Closing or dropping [`ProcessStdin`] delivers EOF.
    ///
    /// # Errors
    ///
    /// Returns an error if command resolution, environment construction,
    /// package mounting, compilation, or process startup fails.
    pub async fn spawn(&mut self) -> Result<Process> {
        self.sandbox.ensure_open()?;
        for path in self.current_dir.iter().chain(&self.default_dir) {
            validate_guest_path(path)?;
        }
        #[cfg(not(feature = "sys"))]
        if [self.stdin, self.stdout, self.stderr].contains(&Stdio::Inherit) {
            return Err(Error::CapabilityUnavailable {
                capability: "inherited stdio needs a native client",
            });
        }
        let admission = self.sandbox.admit()?;
        let command = self.clone();
        let services = self.sandbox.inner.client.inner.services.clone();
        services
            .run(move || {
                Box::pin(async move {
                    let result = command.spawn_owned().await;
                    drop(admission);
                    result
                })
            })
            .await
    }
    async fn spawn_owned(self) -> Result<Process> {
        // A guest path runs that file, as `execvp` does for a name with a slash; anything
        // else names a package command.
        let guest_path = match &self.selector {
            CommandSelector::Name(name) if self.module.is_none() && name.starts_with('/') => {
                Some(name.clone())
            }
            _ => None,
        };
        let (selected, mut packages) = if guest_path.is_some() || self.module.is_some() {
            (None, self.installed()?)
        } else {
            let (package, name, packages) = self.resolve()?;
            (Some((package, name)), packages)
        };
        // The loader checks the modules it compiles.
        if let (Some(SuppliedModule::Compiled(_, module)), Some(validate)) = (
            &self.module,
            &self.sandbox.inner.client.inner.validate_module,
        ) {
            validate.validate(module).map_err(execution)?;
        }
        if let Some((package, _)) = &selected {
            packages.retain(|other| !other.same_as(package));
            packages.insert(0, package.clone());
        }
        let limit = self
            .output_bytes
            .unwrap_or(self.sandbox.inner.client.inner.output_bytes);
        let stdout_capture = CaptureHandle::new(limit);
        let stderr_capture = CaptureHandle::new(limit);
        let terminal = self.terminal;
        let stdin_mode = if terminal.is_some() {
            Stdio::Piped
        } else {
            self.stdin
        };
        let stdout_mode = self.stdout;
        let stderr_mode = self.stderr;
        #[cfg(feature = "sys")]
        let inherited = [stdin_mode, stdout_mode, stderr_mode]
            .contains(&Stdio::Inherit)
            .then(wlk_host::Stdio::inherit);
        let (input, process_stdin, stdin_closer): (Arc<dyn ByteSource>, _, _) =
            if stdin_mode == Stdio::Inherit {
                #[cfg(feature = "sys")]
                let source = inherited.as_ref().unwrap().stdin.clone();
                // Typed, so that both builds make the same tuple below.
                #[cfg(not(feature = "sys"))]
                #[allow(clippy::diverging_sub_expression)]
                let source: Arc<dyn ByteSource> = unreachable!("rejected in `spawn`");
                (source, None, None)
            } else if stdin_mode == Stdio::Piped {
                let (guest, user, closer) = bounded_pipe(self.stream_bytes);
                (
                    Arc::new(Input(Mutex::new(guest))),
                    Some(ProcessStdin::new(user)),
                    Some(closer),
                )
            } else {
                (Arc::new(wlk_host::EmptySource), None, None)
            };
        #[cfg(feature = "sys")]
        let (inherited_stdout, inherited_stderr): (Option<Arc<dyn ByteSink>>, _) = (
            inherited.as_ref().map(|stdio| stdio.stdout.clone()),
            inherited.as_ref().map(|stdio| stdio.stderr.clone()),
        );
        #[cfg(not(feature = "sys"))]
        let (inherited_stdout, inherited_stderr): (Option<Arc<dyn ByteSink>>, _) = (None, None);
        let (stdout, process_stdout, stdout_closer) = guest_output(
            stdout_mode,
            &stdout_capture,
            self.stream_bytes,
            inherited_stdout,
        );
        let (stderr, process_stderr, stderr_closer) = guest_output(
            stderr_mode,
            &stderr_capture,
            self.stream_bytes,
            inherited_stderr,
        );
        let runner = self
            .sandbox
            .inner
            .runner
            .clone()
            .ok_or(Error::CapabilityUnavailable {
                capability: "running a program needs a runner, such as WASIX",
            })?;
        let (extensions, requests) = self.sandbox.inner.extensions.make();
        let sandbox = self.sandbox.clone();
        let services = sandbox.inner.client.inner.services.clone();
        let runtime = sandbox.inner.client.inner.runtime.clone();
        let timeout = self.timeout;
        let program = match (selected, guest_path, self.module.clone()) {
            (Some((package, name)), _, _) => Program::Command { package, name },
            (None, Some(path), _) => Program::GuestPath(path),
            (None, None, Some(module)) => Program::Module(module),
            (None, None, None) => unreachable!("a command is a package's, a path or a module"),
        };
        let streams = Streams {
            stdin: input,
            stdout: stdout.clone(),
            stderr: stderr.clone(),
            inherited_stdin: stdin_mode == Stdio::Inherit,
        };
        let launch = Launch {
            command: self,
            program,
            packages,
            streams,
            terminal,
            extensions,
            requests,
        };
        let Started {
            running,
            console,
            finished,
        } = runner.start(launch).await?;
        let control = crate::process::ProcessControl::new(
            running,
            stdin_closer,
            stdout_closer.into_iter().chain(stderr_closer).collect(),
            runtime,
        );
        if let Err(error) = sandbox.register_process(&control) {
            control.kill();
            let _ = finished.await;
            return Err(error);
        }
        let supervisor = control.clone();
        services.spawn_local(Box::pin(async move {
            let result = finished.await;
            drop(stdout);
            drop(stderr);
            supervisor.finish(result);
        }))?;
        let process = Process::new(
            control,
            process_stdin,
            process_stdout.map(ProcessStdout::new),
            process_stderr.map(ProcessStderr::new),
            stdout_capture,
            stderr_capture,
            console,
        );
        if let Some(duration) = timeout {
            let handle = process.handle();
            services.spawn_local(Box::pin(async move {
                handle.kill_on_timeout(duration).await;
            }))?;
        }
        Ok(process)
    }

    fn installed(&self) -> Result<Vec<Package>> {
        Ok(self
            .sandbox
            .inner
            .packages
            .read()
            .map_err(|_| Error::InternalState {
                message: "the installed-package lock is poisoned".to_owned(),
            })?
            .clone())
    }

    fn resolve(&self) -> Result<(Package, String, Vec<Package>)> {
        let packages = self.installed()?;

        let selected = match &self.selector {
            CommandSelector::Name(name) => {
                let matches: Vec<_> = packages
                    .iter()
                    .filter(|package| package.inner.binary.get_command(name).is_some())
                    .cloned()
                    .collect();
                match matches.as_slice() {
                    [] => {
                        return Err(Error::CommandNotFound {
                            command: name.clone(),
                        });
                    }
                    [package] => (package.clone(), name.clone()),
                    [first, rest @ ..]
                        if rest.iter().all(|other| same_command(first, other, name)) =>
                    {
                        (first.clone(), name.clone())
                    }
                    many => {
                        return Err(Error::CommandAmbiguous {
                            command: name.clone(),
                            packages: many.iter().map(Package::id).collect(),
                        });
                    }
                }
            }
            CommandSelector::Ref(command) => {
                let Some(package) = packages
                    .iter()
                    .find(|package| package.same_as(command.package()))
                else {
                    return Err(Error::PackageNotInstalled {
                        package: command.package().id(),
                    });
                };
                (package.clone(), command.name().to_owned())
            }
            CommandSelector::Package(requested) => {
                let Some(package) = packages.iter().find(|package| package.same_as(requested))
                else {
                    return Err(Error::PackageNotInstalled {
                        package: requested.id(),
                    });
                };
                let entrypoint = package
                    .inner
                    .binary
                    .infer_entrypoint()
                    .map_err(|_| Error::PackageHasNoEntrypoint {
                        package: package.id(),
                    })?
                    .to_owned();
                (package.clone(), entrypoint)
            }
        };
        Ok((selected.0, selected.1, packages))
    }
}

/// Several installed packages can expose one dependency's command, such as
/// `echo` from a shared coreutils. That is a single command, not an ambiguity.
fn same_command(a: &Package, b: &Package, name: &str) -> bool {
    match (
        a.inner.binary.get_command(name),
        b.inner.binary.get_command(name),
    ) {
        (Some(a), Some(b)) => {
            a.package() == b.package() && a.hash() == b.hash() && a.metadata() == b.metadata()
        }
        _ => false,
    }
}

pub(crate) fn execution(error: impl std::fmt::Display) -> Error {
    Error::Execution {
        message: error.to_string(),
    }
}
struct Input(Mutex<PipeReader>);
impl ByteSource for Input {
    fn poll_read(&self, cx: &mut Context<'_>, bytes: &mut [u8]) -> Poll<std::io::Result<usize>> {
        let mut read = ReadBuf::new(bytes);
        match Pin::new(&mut *self.0.lock().unwrap()).poll_read(cx, &mut read) {
            Poll::Ready(Ok(())) => Poll::Ready(Ok(read.filled().len())),
            Poll::Ready(Err(error)) => Poll::Ready(Err(error)),
            Poll::Pending => Poll::Pending,
        }
    }
}
enum OutputSink {
    Pipe(Mutex<PipeWriter>, CaptureHandle),
    Capture(CaptureHandle),
    Null,
}
impl ByteSink for OutputSink {
    fn write<'a>(&'a self, data: &'a [u8]) -> LocalFuture<'a, std::io::Result<usize>> {
        Box::pin(futures::future::poll_fn(move |cx| match self {
            Self::Pipe(writer, capture) => {
                match Pin::new(&mut *writer.lock().unwrap()).poll_write(cx, data) {
                    Poll::Ready(Ok(accepted)) => {
                        capture.retain(&data[..accepted]);
                        Poll::Ready(Ok(accepted))
                    }
                    result => result,
                }
            }
            Self::Capture(capture) => {
                capture.retain(data);
                Poll::Ready(Ok(data.len()))
            }
            Self::Null => Poll::Ready(Ok(data.len())),
        }))
    }
}
/// The guest's side of one output stream; `inherited` is the host's own stream, for
/// [`Stdio::Inherit`].
fn guest_output(
    mode: Stdio,
    capture: &CaptureHandle,
    capacity: usize,
    inherited: Option<Arc<dyn ByteSink>>,
) -> (
    Arc<dyn ByteSink>,
    Option<PipeReader>,
    Option<crate::stream::PipeCloser>,
) {
    match mode {
        Stdio::Piped => {
            let (user, guest, closer) = bounded_pipe(capacity);
            (
                Arc::new(OutputSink::Pipe(Mutex::new(guest), capture.clone())),
                Some(user),
                Some(closer),
            )
        }
        Stdio::Capture => (Arc::new(OutputSink::Capture(capture.clone())), None, None),
        Stdio::Null => (Arc::new(OutputSink::Null), None, None),
        Stdio::Inherit => (
            inherited.expect("inherited stdio is built for an inherited stream"),
            None,
            None,
        ),
    }
}

/// A guest that exits before consuming all of its stdin is not a failure:
/// `head -1`, an early crash, or a timeout all legitimately abandon input.
fn tolerate_early_exit(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::WriteZero
            ) =>
        {
            Ok(())
        }
        other => other,
    }
}

/// A process exit status.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExitStatus {
    code: i32,
}

impl ExitStatus {
    pub(crate) fn from_code(code: i32) -> Self {
        Self { code }
    }
    #[must_use]
    pub fn success(self) -> bool {
        self.code == 0
    }

    #[must_use]
    pub fn code(self) -> i32 {
        self.code
    }
}

/// Bytes captured from one completed process stream.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CapturedOutput {
    bytes: Bytes,
    truncated: bool,
}

impl CapturedOutput {
    pub(crate) fn from_parts(bytes: Vec<u8>, truncated: bool) -> Self {
        Self {
            bytes: bytes.into(),
            truncated,
        }
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// Decode the bytes synchronously.
    ///
    /// # Errors
    ///
    /// Returns an error when the captured bytes are not valid UTF-8.
    pub fn text(&self) -> Result<String> {
        Ok(String::from_utf8(self.bytes.to_vec())?)
    }

    #[must_use]
    pub fn truncated(&self) -> bool {
        self.truncated
    }
}

/// A completed command and its captured output.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Output {
    pub status: ExitStatus,
    /// Why the process stopped: its own exit, SDK termination, or a timeout.
    pub reason: ExitReason,
    pub stdout: CapturedOutput,
    pub stderr: CapturedOutput,
}

impl Output {
    /// True only when the guest exited on its own with a zero status.
    #[must_use]
    pub fn ok(&self) -> bool {
        self.reason == ExitReason::Exited && self.status.success()
    }

    /// Convert an unsuccessful completion into a typed error.
    ///
    /// # Errors
    ///
    /// Returns [`ProcessExitError`] when the process did not exit successfully,
    /// including termination and timeout outcomes.
    pub fn check(self) -> Result<Self> {
        if self.ok() {
            Ok(self)
        } else {
            Err(ProcessExitError::new(self).into())
        }
    }

    /// Check success and synchronously decode stdout.
    ///
    /// # Errors
    ///
    /// Returns [`ProcessExitError`] for an unsuccessful completion or a UTF-8
    /// error when stdout is not valid UTF-8.
    pub fn text(&self) -> Result<String> {
        if !self.ok() {
            return Err(ProcessExitError::new(self.clone()).into());
        }
        self.stdout.text()
    }
}

#[cfg(test)]
mod tests {
    use super::{CapturedOutput, ExitReason, ExitStatus, Output};

    #[tokio::test]
    async fn direct_output_sinks_retain_only_accepted_pipe_prefixes() {
        use super::guest_output;
        use crate::{Stdio, capture::CaptureHandle};
        use tokio::io::AsyncReadExt;

        let capture = CaptureHandle::new(6);
        let (sink, reader, closer) = guest_output(Stdio::Piped, &capture, 4, None);
        let mut reader = reader.unwrap();
        assert_eq!(sink.write(b"abcdefgh").await.unwrap(), 4);
        assert_eq!(capture.snapshot(), (b"abcd".to_vec(), false));
        let mut pending = sink.write(b"efgh");
        assert!(futures::poll!(&mut pending).is_pending());
        drop(pending);
        assert_eq!(capture.snapshot(), (b"abcd".to_vec(), false));
        let mut accepted = [0; 4];
        reader.read_exact(&mut accepted).await.unwrap();
        assert_eq!(&accepted, b"abcd");
        assert_eq!(sink.write(b"efgh").await.unwrap(), 4);
        let mut revoked = sink.write(b"ij");
        assert!(futures::poll!(&mut revoked).is_pending());
        closer.unwrap().close();
        assert_eq!(
            revoked.await.unwrap_err().kind(),
            std::io::ErrorKind::BrokenPipe
        );
        assert_eq!(capture.snapshot(), (b"abcdef".to_vec(), true));
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).await.unwrap();
        assert_eq!(rest, b"efgh");
        for mode in [Stdio::Capture, Stdio::Null] {
            let capture = CaptureHandle::new(2);
            let (sink, reader, closer) = guest_output(mode, &capture, 1, None);
            assert!(reader.is_none() && closer.is_none());
            assert_eq!(sink.write(b"full output").await.unwrap(), 11);
            assert_eq!(
                capture.snapshot(),
                if mode == Stdio::Capture {
                    (b"fu".to_vec(), true)
                } else {
                    (Vec::new(), false)
                }
            );
        }
    }

    /// Two roots that share a dependency both expose its commands. Those
    /// resolve to the one command; a same-named command declared by another
    /// package is still ambiguous.
    #[cfg(feature = "wasix")]
    #[tokio::test(flavor = "multi_thread")]
    async fn shared_dependency_commands_are_not_ambiguous() {
        use wasmer_config::package::{PackageHash, PackageId};
        use wasmer_package::commands::BinaryPackageCommand;
        use wasmer_types::ModuleHash;

        use crate::{CacheConfig, Package, Wasmer, WasmerConfig, package::PackageData};

        let wasm = wat::parse_str(
            r#"(module
              (import "wasi_snapshot_preview1" "fd_write"
                (func $write (param i32 i32 i32 i32) (result i32)))
              (memory (export "memory") 1)
              (data (i32.const 32) "hello")
              (func (export "_start")
                (i32.store (i32.const 0) (i32.const 32))
                (i32.store (i32.const 4) (i32.const 5))
                (drop (call $write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8)))))"#,
        )
        .unwrap();
        let hash = ModuleHash::sha256(&wasm);
        let id = |byte| PackageId::Hash(PackageHash::from_sha256_bytes([byte; 32]));
        let package = |root: PackageId, declared_by: PackageId| {
            let command = BinaryPackageCommand::new(
                "echo".into(),
                webc::metadata::Command {
                    runner: "https://webc.org/runner/wasi".into(),
                    ..webc::metadata::Command::default()
                },
                wasm.clone().into(),
                hash,
                None,
                declared_by.clone(),
                declared_by,
            );
            Package::from_binary(PackageData {
                id: root,
                commands: vec![command],
                entrypoint_cmd: None,
                source: None,
                root: None,
                host_mounts: vec![],
            })
        };
        let shared = id(0);
        let cache = tempfile::TempDir::new().unwrap();
        let client = Wasmer::with_config(WasmerConfig {
            cache: CacheConfig {
                root: cache.path().into(),
                ..Default::default()
            },
            ..WasmerConfig::default()
        })
        .unwrap();
        let sandbox = client
            .sandboxes()
            .create()
            .package(package(id(1), shared.clone()))
            .package(package(id(2), shared))
            .await
            .unwrap();
        let output = sandbox.command("echo").run().await.unwrap();
        assert_eq!(output.text().unwrap(), "hello");
        let own = package(id(3), id(3));
        sandbox.install_package(own).await.unwrap();
        let error = sandbox.command("echo").run().await.unwrap_err();
        assert_eq!(error.code(), "COMMAND_AMBIGUOUS");
        sandbox.close().await.unwrap();
        client.shutdown().await.unwrap();
    }

    #[test]
    fn text_is_synchronous_and_checked() {
        let output = Output {
            status: ExitStatus { code: 0 },
            reason: ExitReason::Exited,
            stdout: CapturedOutput::from_parts(b"hello".to_vec(), false),
            stderr: CapturedOutput::from_parts(Vec::new(), false),
        };
        assert_eq!(output.text().unwrap(), "hello");
    }

    #[test]
    fn checked_output_preserves_nonzero_result() {
        let output = Output {
            status: ExitStatus { code: 7 },
            reason: ExitReason::Exited,
            stdout: CapturedOutput::from_parts(b"partial".to_vec(), false),
            stderr: CapturedOutput::from_parts(b"failed".to_vec(), false),
        };
        let error = output.check().unwrap_err();
        let crate::Error::ProcessExit(error) = error else {
            panic!("expected process exit error");
        };
        assert_eq!(error.output().status.code(), 7);
        assert_eq!(error.output().stdout.bytes(), b"partial");
    }

    #[test]
    fn terminated_output_is_not_ok_even_with_zero_status() {
        let output = Output {
            status: ExitStatus { code: 0 },
            reason: ExitReason::Terminated,
            stdout: CapturedOutput::from_parts(Vec::new(), false),
            stderr: CapturedOutput::from_parts(Vec::new(), false),
        };
        assert!(!output.ok());
        assert!(output.check().is_err());
    }

    #[test]
    fn exit_error_includes_stderr_excerpt() {
        let output = Output {
            status: ExitStatus { code: 1 },
            reason: ExitReason::Exited,
            stdout: CapturedOutput::from_parts(Vec::new(), false),
            stderr: CapturedOutput::from_parts(b"boom: missing file".to_vec(), false),
        };
        let message = output.check().unwrap_err().to_string();
        assert!(message.contains("status 1"), "{message}");
        assert!(message.contains("boom: missing file"), "{message}");
    }
}
