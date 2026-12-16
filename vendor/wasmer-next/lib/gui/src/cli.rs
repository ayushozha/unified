//! Runs a WASIX module with the GUI imports installed.
//!
//! This is the standalone runner behind the `gui_wasmer` binary and the
//! tests. Embedders do the same thing with their own runtime: build a
//! [`GuiCtx`] and register its extension.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use wasix_runtime::{
    ByteSink, EmptySource, Executor, Host, InstantiationHook, LocalFuture, MachineBuilder,
    MachineSyscalls, ProcessConfig, Stdio, ThreadStart, TokioHost,
};
use wasmer::sys::{Cranelift, EngineBuilder, Features};

use crate::script::{Player, Script};
use crate::{GuiCtx, GuiExtension};

/// What a captured run produced.
#[derive(Debug, Clone)]
pub struct RunOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

fn create_engine() -> wasmer::Engine {
    // wasixcc builds use the exception-handling proposal for setjmp/longjmp
    // and C++ exceptions.
    let mut features = Features::default();
    features.exceptions(true);
    EngineBuilder::new(Cranelift::default())
        .set_features(Some(features))
        .engine()
        .into()
}

/// Keeps what the guest writes, and passes it on to `echo`.
struct Capture {
    echo: Option<Arc<dyn ByteSink>>,
    bytes: Mutex<Vec<u8>>,
}

impl Capture {
    fn new(echo: Option<Arc<dyn ByteSink>>) -> Arc<Self> {
        Arc::new(Self {
            echo,
            bytes: Mutex::default(),
        })
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes.lock().expect("not poisoned")).into_owned()
    }
}

impl ByteSink for Capture {
    fn write<'a>(&'a self, data: &'a [u8]) -> LocalFuture<'a, io::Result<usize>> {
        Box::pin(async move {
            let written = match &self.echo {
                Some(echo) => echo.write(data).await?,
                None => data.len(),
            };
            let mut bytes = self.bytes.lock().expect("not poisoned");
            bytes.extend_from_slice(&data[..written]);
            Ok(written)
        })
    }
}

/// The stack of a thread that runs a guest: in a debug build the machine's own
/// frames alone outgrow Rust's default. Pages are committed as they are used.
const GUEST_STACK_BYTES: usize = 64 * 1024 * 1024;

/// [`TokioHost`], with guest threads on stacks of [`GUEST_STACK_BYTES`].
struct GuestThreads(TokioHost);

impl Executor for GuestThreads {
    fn spawn_local(&self, future: LocalFuture<'static, ()>) {
        self.0.executor().spawn_local(future);
    }

    fn spawn_blocking(&self, work: Box<dyn FnOnce() + Send>) -> LocalFuture<'static, ()> {
        self.0.executor().spawn_blocking(work)
    }

    fn spawn_thread(&self, start: ThreadStart) -> io::Result<()> {
        let runtime = tokio::runtime::Handle::try_current().map_err(io::Error::other)?;
        std::thread::Builder::new()
            .name("wasixv2-guest".into())
            .stack_size(GUEST_STACK_BYTES)
            .spawn(move || {
                let local = tokio::task::LocalSet::new();
                runtime.block_on(local.run_until(start()));
            })?;
        Ok(())
    }
}

/// A hook of the machine this runs its guests on.
type Hook = Arc<dyn InstantiationHook<MachineSyscalls>>;

/// What a run's guests are given besides WASIX.
#[derive(Clone)]
pub struct Hooks {
    gui: GuiExtension,
    additional: Vec<Hook>,
}

impl From<GuiExtension> for Hooks {
    fn from(gui: GuiExtension) -> Self {
        Self {
            gui,
            additional: Vec::new(),
        }
    }
}

impl Hooks {
    /// Registers another host hook after the GUI hook.
    pub fn with_instantiation_hook(
        mut self,
        hook: impl InstantiationHook<MachineSyscalls>,
    ) -> Self {
        self.additional.push(Arc::new(hook));
        self
    }
}

fn run(hooks: Hooks, wasm_path: &Path, args: &[String], stdio: Stdio) -> Result<i32> {
    // The guest's main thread is made here, so that it has the stack it needs
    // whatever thread the caller is on.
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("wasixv2-guest".into())
            .stack_size(GUEST_STACK_BYTES)
            .spawn_scoped(scope, || drive(hooks, wasm_path, args, stdio))
            .context("failed to start the thread that runs the guest")?
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

fn drive(hooks: Hooks, wasm_path: &Path, args: &[String], stdio: Stdio) -> Result<i32> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to create the tokio runtime for WASIX")?;
    let wasm = std::fs::read(wasm_path)
        .with_context(|| format!("failed to read {}", wasm_path.display()))?;
    let engine = create_engine();
    let module =
        wasix_runtime::load(&engine, &wasm).context("failed to compile the wasm module")?;
    let program = wasm_path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("guest");
    let config = ProcessConfig {
        args: std::iter::once(program.to_owned())
            .chain(args.iter().cloned())
            .collect(),
        env: Vec::new(),
        stdio,
    };

    let host: Arc<dyn Host> = Arc::new(TokioHost::default());
    let mut builder = MachineBuilder::new(host)
        .task_executor(Arc::new(GuestThreads(TokioHost::default())))
        .instantiation_hook(Arc::new(hooks.gui));
    for hook in hooks.additional {
        builder = builder.instantiation_hook(hook);
    }
    let local = tokio::task::LocalSet::new();
    let exit_code = runtime.block_on(local.run_until(async {
        let machine = builder.build();
        let exit_code = machine
            .run_module(&engine, &module, config)
            .await
            .context("failed to run the WASIX module");
        machine.shutdown().await;
        exit_code
    }));
    drop(local);
    // A host read of stdin may still be under way: it does not keep the run.
    runtime.shutdown_background();
    exit_code
}

/// Runs `wasm_path` with the process's own stdio. Returns the exit code.
pub fn run_wasix_main(hooks: impl Into<Hooks>, wasm_path: &Path, args: &[String]) -> Result<i32> {
    run(hooks.into(), wasm_path, args, Stdio::inherit())
}

/// Runs `wasm_path` and captures what it prints. With `echo`, the output is
/// also forwarded to this process's stdout and stderr as it arrives.
pub fn run_wasix_main_capture(
    hooks: impl Into<Hooks>,
    wasm_path: &Path,
    args: &[String],
    echo: bool,
) -> Result<RunOutput> {
    let inherited = echo.then(Stdio::inherit);
    let stdout = Capture::new(inherited.as_ref().map(|stdio| stdio.stdout.clone()));
    let stderr = Capture::new(inherited.as_ref().map(|stdio| stdio.stderr.clone()));
    let stdio = Stdio {
        stdin: Arc::new(EmptySource),
        stdout: stdout.clone(),
        stderr: stderr.clone(),
    };
    let exit_code = run(hooks.into(), wasm_path, args, stdio)?;
    Ok(RunOutput {
        exit_code,
        stdout: stdout.text(),
        stderr: stderr.text(),
    })
}

/// How long a guest may go on after its script before the run is given up.
const AFTER_SCRIPT: Duration = Duration::from_secs(20);

/// Runs `wasm_path` on a headless window system while `script` plays the
/// user, and captures what the guest prints.
///
/// The guest is expected to end by itself, usually because the script's last
/// step closes its window. One that is still waiting for input when the
/// script is over is stopped, and that is an error.
pub fn run_scripted(
    wasm_path: &Path,
    args: &[String],
    script: Script,
    echo: bool,
) -> Result<RunOutput> {
    run_scripted_into(wasm_path, args, script, echo, None)
}

/// [`run_scripted`], with a directory for the script's `screenshot` steps to
/// write what the guest's windows show.
pub fn run_scripted_into(
    wasm_path: &Path,
    args: &[String],
    script: Script,
    echo: bool,
    screenshots: Option<&Path>,
) -> Result<RunOutput> {
    let system = script.system()?;
    let ctx = GuiCtx::builder()
        .window_system(Arc::new(system.clone()))
        .policy(script.policy()?)
        .limits(script.limits())
        .build();
    let scope = ctx.scope();
    let exited = Arc::new(AtomicBool::new(false));

    let user = {
        let (scope, exited) = (scope.clone(), Arc::clone(&exited));
        let screenshots = screenshots.map(Path::to_path_buf);
        let paced = system.options().redraws == crate::headless::HeadlessRedraws::Paced;
        std::thread::spawn(move || -> Result<()> {
            let mut player = Player::new(&system).screenshots(screenshots);
            let played = player.play(&script.steps).and_then(|()| {
                let over = Instant::now();
                loop {
                    if exited.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    if system.is_idle() {
                        if !paced {
                            return Err(anyhow!(
                                "the script is over and the guest is still waiting for input"
                            ));
                        }
                        // A guest that draws frame after frame waits for the
                        // display, not for its user: the display goes on.
                        system.advance(system.frame_interval().as_nanos() as u64);
                    }
                    if over.elapsed() >= AFTER_SCRIPT {
                        return Err(anyhow!("the guest did not end after the script"));
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            if played.is_err() {
                // Whatever the guest is doing, it must not outlive the run.
                scope.close();
            }
            played
        })
    };

    let output = run_wasix_main_capture(scope.extension(), wasm_path, args, echo);
    exited.store(true, Ordering::Release);
    user.join()
        .map_err(|_| anyhow!("the script player panicked"))??;
    output
}
