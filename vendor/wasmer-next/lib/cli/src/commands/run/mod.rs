mod extensions;
mod machine;
mod package_source;
mod progress;
mod target;
#[cfg(unix)]
mod terminal;
#[cfg(unix)]
mod terminal_signals;
mod wasi;

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
};

use anyhow::{Context, Error, bail};
use clap::Parser;
use colored::Colorize;
use wasmer::{Function, Instance, Module, RuntimeError, Store, Type, Value, wat2wasm};
use wasmer_types::target::Target;

use crate::{
    backend::{Profiler, RuntimeOptions},
    commands::run::target::TargetOnDisk,
    config::WasmerEnv,
    error::PrettyError,
    logging::Output,
    utils::progress::Progress,
};

use self::{
    machine::{Program, runs_on_machine, wasm_runs_on_machine},
    package_source::CliPackageSource,
    wasi::Wasi,
};

/// The unstable `wasmer run` subcommand.
///
/// WASIX and WASI programs run on the WASIX v2 kernel: WASIX v2 modules natively, WASIX v1 and
/// WASI preview1 modules through its v1 compatibility ABI. A module with neither ABI's imports
/// runs as plain WebAssembly. A module runs as it was built: a busy loop in it takes no
/// signals until its next system call, and only the third Ctrl-C in a row interrupts it.
#[derive(Debug, Parser)]
pub struct Run {
    #[clap(flatten)]
    env: WasmerEnv,
    #[clap(flatten)]
    rt: RuntimeOptions,
    #[clap(flatten)]
    wasi: crate::commands::run::Wasi,
    /// Set the default stack size (default is 1048576)
    #[clap(long = "stack-size")]
    stack_size: Option<usize>,
    /// The command of a webc package to run, instead of its entrypoint.
    #[clap(short, long, aliases = &["command", "command-name"])]
    entrypoint: Option<String>,
    /// The function to invoke. WASIX and WASI programs always start at `_start`.
    #[clap(short, long)]
    invoke: Option<String>,
    /// Generate a coredump at this path if a WebAssembly trap occurs
    #[clap(name = "COREDUMP_PATH", long)]
    coredump_on_trap: Option<PathBuf>,
    /// Give guests the experimental N-API imports even when the program is not found to
    /// import them, as for a module a guest starts from a mounted directory. A program that
    /// imports N-API gets it without this option
    #[clap(long = "experimental-napi")]
    experimental_napi: bool,
    /// Whether the run gives its guests N-API ([`Run::give_napi`]). The modules' validator,
    /// which the client is made with, reads it once the program is loaded.
    #[clap(skip)]
    napi: Arc<AtomicBool>,
    /// Enable experimental GUI imports (windows, input, clipboard) for modules that require
    /// them
    #[clap(long = "experimental-gui")]
    experimental_gui: bool,
    /// Enable experimental WebGPU imports for modules that require them
    #[clap(long = "experimental-webgpu")]
    experimental_webgpu: bool,
    /// Enable experimental audio and video imports for modules that require them
    #[clap(long = "experimental-media")]
    experimental_media: bool,
    /// What the run grants its guests of the window system and the GPU. Set before the run
    /// where they open windows on the desktop, and headless otherwise.
    #[cfg(feature = "gui")]
    #[clap(skip)]
    gui: std::sync::OnceLock<wasmer_gui::GuiCtx>,
    #[cfg(feature = "webgpu")]
    #[clap(skip)]
    webgpu: std::sync::OnceLock<wasmer_webgpu::WebGpuCtx>,
    /// The file, URL, or package to run.
    #[clap(value_parser = CliPackageSource::infer)]
    input: CliPackageSource,
    /// Command-line arguments passed to the package
    args: Vec<String>,
}

/// The guest exited with a non-zero status, which `wasmer run` exits with.
#[derive(Debug, thiserror::Error)]
#[error("the program exited with status {0}")]
struct GuestExit(i32);

impl Run {
    pub fn execute(self, output: Output) -> ! {
        // First: WebGPU guests draw on the windows of the GUI, if it has any.
        #[cfg(feature = "gui-window")]
        if self.experimental_gui {
            self.execute_with_gui_windows(output)
        }
        #[cfg(feature = "webgpu-window")]
        if self.experimental_webgpu {
            self.execute_with_webgpu_windows(output)
        }
        let result = self.execute_inner(output);
        exit_with_wasi_exit_code(result);
    }

    #[tracing::instrument(level = "debug", name = "wasmer_run", skip_all)]
    fn execute_inner(self, output: Output) -> Result<(), Error> {
        self.print_option_warnings();

        let pb = Progress::new(output.quiet);
        pb.set_message("Initializing the WebAssembly VM");

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let handle = runtime.handle().clone();

        let _guard = handle.enter();

        // What the input file holds. A `#!` script's module is its interpreter's.
        let file = match &self.input {
            CliPackageSource::File(path) if !machine::is_script(path) => {
                Some((path, TargetOnDisk::from_file(path)?))
            }
            _ => None,
        };
        let wasm = file
            .as_ref()
            .and_then(|(path, target)| module_bytes(path, target));
        let target = Target::default();
        // Each backend's engine enables every feature it supports, so the module is not
        // validated to pick one: compiling it validates it, and a cached module skips both.
        let backend = *self
            .rt
            .get_available_backends()?
            .first()
            .context("no compiler backend enabled")?;
        let engine = backend.get_engine(&target, &self.rt)?;
        tracing::info!("Executing on backend {:?}", engine.deterministic_id());

        #[cfg(feature = "sys")]
        if engine.is_sys()
            && let Some(stack_size) = self.stack_size
        {
            wasmer_vm::set_stack_size(stack_size);
        }

        pb.set_message("Loading the program");
        let program = match (&self.input, file) {
            // A `#!` script runs as its interpreter does on Linux: the kernel's `execve` reads
            // the `#!` line and starts the interpreter it names, from the guest's filesystem.
            (CliPackageSource::File(path), None) => {
                let (guest, script_dir) = self.script_guest_path(path)?;
                Program::Script { guest, script_dir }
            }
            (CliPackageSource::File(path), Some((_, target))) => match (target, wasm) {
                (TargetOnDisk::WebAssemblyBinary | TargetOnDisk::Wat, Some(wasm)) => {
                    if !wasm_runs_on_machine(&wasm)? {
                        pb.clear();
                        let module = Module::new(&engine, &wasm)
                            .with_context(|| format!("Unable to compile \"{}\"", path.display()))?;
                        return self.execute_pure_wasm_module(&module);
                    }
                    Program::Module {
                        path: path.clone(),
                        wasm,
                    }
                }
                (TargetOnDisk::WebAssemblyBinary | TargetOnDisk::Wat, None) => {
                    bail!("Unable to read \"{}\"", path.display())
                }
                (TargetOnDisk::Artifact, _) => {
                    pb.set_message("Deserializing pre-compiled WebAssembly module");
                    // SAFETY: as `wasmer run` always has, it trusts the artifact it is given.
                    let module = unsafe { Module::deserialize_from_file(&engine, path)? };
                    if !runs_on_machine(&module)? {
                        pb.clear();
                        return self.execute_pure_wasm_module(&module);
                    }
                    Program::Compiled {
                        path: path.clone(),
                        engine: engine.clone(),
                        module,
                    }
                }
                (TargetOnDisk::LocalWebc, _) => Program::Package {
                    source: wasmer_sdk::PackageSource::path(path.clone()),
                    registry: None,
                },
            },
            (CliPackageSource::Dir(dir), _) => Program::Package {
                source: wasmer_sdk::PackageSource::path(dir.clone()),
                registry: None,
            },
            (CliPackageSource::Package(specifier), _) => Program::Package {
                source: wasmer_sdk::PackageSource::registry(specifier.to_string()),
                registry: Some(specifier.to_string()),
            },
        };
        self.execute_program(program, (backend, engine), &handle, &pb)
    }

    #[tracing::instrument(skip_all)]
    fn execute_pure_wasm_module(&self, module: &Module) -> Result<(), Error> {
        // An instance without N-API imports costs nothing, so the module tells alone.
        self.give_napi(machine::imports_from(module, extensions::NAPI_NAMESPACE));
        // A host API the module imports and the run did not enable is named, not unknown.
        self.module_validator().validate(module)?;
        // The rest of the execution happens in the main thread, so we can create the
        // store here.
        let mut store = self.rt.get_store()?;
        // Plain WebAssembly has no system interface: all it can import is the host APIs.
        let plain = wasmer_sdk::PlainInstance::new(&mut store, module, &self.plain_extensions())
            .context("Unable to instantiate the WebAssembly module")?;
        let result = self.invoke_entry(&mut store, plain.instance());
        plain.close(&mut store);
        result
    }

    /// Calls the function `--invoke` names, or `_start`, and prints what it returns.
    fn invoke_entry(&self, store: &mut Store, instance: &Instance) -> Result<(), Error> {
        let entry_function  = match &self.invoke {
            Some(entry) => {
                instance.exports
                    .get_function(entry)
                    .with_context(|| format!("The module doesn't export a function named \"{entry}\""))?
            },
            None => {
                instance.exports.get_function("_start")
                    .context("The module doesn't export a \"_start\" function. Either implement it or specify an entry function with --invoke")?
            }
        };

        let result = invoke_function(store, entry_function, &self.args)?;

        match result {
            Ok(return_values) => {
                outln!(
                    "{}",
                    return_values
                        .iter()
                        .map(|val| val.to_string())
                        .collect::<Vec<String>>()
                        .join(" ")
                );
                Ok(())
            }
            Err(err) => {
                bail!("{}", err.display(store));
            }
        }
    }

    fn print_option_warnings(&self) {
        if !self.wasi.include_webcs.is_empty() {
            eprintln!(
                "{}The `{}` option is deprecated: give the `.webc` file or the local registry directory to `{}`, which also adds a file's commands.",
                "warning: ".yellow(),
                "--include-webc".yellow(),
                "--use".yellow()
            );
        }
        if self.rt.experimental_artifact {
            eprintln!(
                "{}The `{}` option is deprecated and has no effect: the native artifact format is the only one.",
                "warning: ".yellow(),
                "--experimental-artifact".yellow()
            );
        }
        // The engine registers a module with the debugger only when it loads the compiled
        // artifact from a file (wasmerio/wasmer-engine#54).
        if let Some(profiler @ (Profiler::Gdb | Profiler::Lldb)) = &self.rt.profiler {
            let option = match profiler {
                Profiler::Gdb => "--profiler gdb",
                _ => "--profiler lldb",
            };
            if !self.wasi.uses_module_cache(&self.rt) {
                eprintln!(
                    "{}The `{}` option registers nothing in this run: a module is registered with the debugger only when it is loaded from the module cache, and this run does not use the cache.",
                    "warning: ".yellow(),
                    option.yellow()
                );
            } else {
                eprintln!(
                    "{}The `{}` option registers a module with the debugger only when it is loaded from the module cache. A module that this run compiles is not registered: run again to load it from the cache.",
                    "warning: ".yellow(),
                    option.yellow()
                );
            }
        }
    }
}

/// The WebAssembly of the file at `path`, when `target` is a module (a `.wat` one converted).
fn module_bytes(path: &Path, target: &TargetOnDisk) -> Option<Vec<u8>> {
    match target {
        TargetOnDisk::WebAssemblyBinary => std::fs::read(path).ok(),
        TargetOnDisk::Wat => {
            let wat = std::fs::read(path).ok()?;
            wat2wasm(&wat).ok().map(|wasm| wasm.into_owned())
        }
        TargetOnDisk::LocalWebc | TargetOnDisk::Artifact => None,
    }
}

fn invoke_function(
    store: &mut Store,
    func: &Function,
    args: &[String],
) -> anyhow::Result<Result<Box<[Value]>, RuntimeError>> {
    let func_ty = func.ty(store);
    let required_arguments = func_ty.params().len();
    let provided_arguments = args.len();

    anyhow::ensure!(
        required_arguments == provided_arguments,
        "Function expected {required_arguments} arguments, but received {provided_arguments}"
    );

    if let Some(result_type) = func_ty.results().iter().find(|ty| ty.is_ref()) {
        bail!("Function result type {result_type} is not supported by --invoke");
    }

    let invoke_args = args
        .iter()
        .zip(func_ty.params().iter())
        .map(|(arg, param_type)| {
            parse_value(arg, *param_type)
                .with_context(|| format!("Unable to convert {arg:?} to {param_type:?}"))
        })
        .collect::<Result<Vec<_>, _>>()?;

    Ok(func.call(store, &invoke_args))
}

fn parse_value(s: &str, ty: wasmer_types::Type) -> Result<Value, Error> {
    let value = match ty {
        Type::I32 => Value::I32(s.parse()?),
        Type::I64 => Value::I64(s.parse()?),
        Type::F32 => Value::F32(s.parse()?),
        Type::F64 => Value::F64(s.parse()?),
        Type::V128 => Value::V128(s.parse()?),
        _ => bail!("There is no known conversion from {s:?} to {ty:?}"),
    };
    Ok(value)
}

/// Exit the current process, with the guest's exit status if the error carries one.
fn exit_with_wasi_exit_code(result: Result<(), Error>) -> ! {
    let exit_code = match result {
        Ok(_) => 0,
        Err(error) => match error.downcast_ref::<GuestExit>() {
            Some(GuestExit(status)) => *status,
            None => {
                eprintln!("{:?}", PrettyError::new(error));
                // Something else happened
                1
            }
        },
    };

    std::io::stdout().flush().ok();
    std::io::stderr().flush().ok();

    std::process::exit(exit_code);
}
