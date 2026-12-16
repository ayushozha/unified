//! What [`Wasix`] tells of a module outside a sandbox: whether it is written for it, and
//! its ahead-of-time compilation.

use crate::{Error, Result, wasix::Wasix};
use wasmer::{CompileError, Engine, Module};

impl Wasix {
    /// Whether `wasm` is written for WASIX: a module that imports WASIX v2, or WASIX v1 or
    /// WASI preview1. A module with neither is plain WebAssembly, which an embedder runs
    /// with [`crate::PlainInstance`]. Only the import section is read.
    ///
    /// # Errors
    ///
    /// Returns [`Error::InvalidArgument`] for a v1 flavour WASIX cannot serve (wasm64).
    pub fn runs_wasm(wasm: &[u8]) -> Result<bool> {
        if wasix_runtime::is_wasixv2_module(wasm) {
            return Ok(true);
        }
        serves(wasix_runtime::is_wasix1_module(wasm))
    }

    /// [`Wasix::runs_wasm`] for a compiled module, such as one deserialized from an
    /// artifact.
    ///
    /// # Errors
    ///
    /// As [`Wasix::runs_wasm`].
    pub fn runs_module(module: &Module) -> Result<bool> {
        if wasix_runtime::targets_wasixv2(module) {
            return Ok(true);
        }
        serves(wasix_runtime::wasix1_module_flavor(module))
    }

    /// Compiles `wasm` with `engine` ahead of a run, for [`crate::Sandbox::command_module`],
    /// as it is. A dynamically linked program does not start from the result: its loader
    /// reads linking metadata from the program's bytes, which a compiled module does not
    /// keep. Run such a program from its bytes ([`crate::Sandbox::command_wasm`]).
    ///
    /// # Errors
    ///
    /// Returns the compiler's error.
    pub fn precompile(engine: &Engine, wasm: &[u8]) -> Result<Module, CompileError> {
        Module::new(engine, wasm)
    }
}

fn serves(flavor: Option<wasix_runtime::V1Flavor>) -> Result<bool> {
    match flavor.map(wasix_runtime::V1Flavor::unsupported_reason) {
        None => Ok(false),
        Some(None) => Ok(true),
        Some(Some(reason)) => Err(Error::InvalidArgument {
            message: reason.to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NATIVE: &str = r#"(module (import "wasixv2" "exit_group" (func (param i32))))"#;
    const PREVIEW1: &str =
        r#"(module (import "wasi_snapshot_preview1" "proc_exit" (func (param i32))))"#;

    fn wasm(source: &str) -> Vec<u8> {
        wat::parse_str(source).unwrap()
    }

    #[cfg(feature = "sys")]
    #[test]
    fn a_module_compiles_ahead_of_a_run_from_its_bytes_as_they_are() {
        // A start function, and a `dylink.0` section with an empty memory-info.
        let mut source = wasm("(module (func $init) (start $init))");
        source.extend_from_slice(b"\0\x0f\x08dylink.0\x01\x04\0\0\0\0");
        let module = Wasix::precompile(&Engine::default(), &source).unwrap();
        let hash = wasmer_types::ModuleHash::new(&source);
        assert_eq!(module.info().hash, Some(hash));
    }

    #[test]
    fn programs_are_told_from_plain_webassembly_by_their_imports() {
        assert!(Wasix::runs_wasm(&wasm(NATIVE)).unwrap());
        assert!(Wasix::runs_wasm(&wasm(PREVIEW1)).unwrap());
        assert!(!Wasix::runs_wasm(&wasm("(module (func (export \"_start\")))")).unwrap());
        assert!(!Wasix::runs_wasm(&wasm(r#"(module (import "env" "f" (func)))"#)).unwrap());

        let wasm64 = wasm(r#"(module (import "wasix_64v1" "proc_exit" (func (param i32))))"#);
        let error = Wasix::runs_wasm(&wasm64).unwrap_err();
        assert!(matches!(
            &error,
            Error::InvalidArgument { message } if message == "wasm64 WASIX v1 modules are not supported"
        ));
    }

    #[cfg(feature = "sys")]
    #[test]
    fn compiled_modules_are_told_apart_as_their_bytes_are() {
        let engine = Engine::default();
        for (source, runs) in [
            (NATIVE, true),
            (PREVIEW1, true),
            ("(module (func (export \"_start\")))", false),
        ] {
            let module = Module::new(&engine, wasm(source)).unwrap();
            assert_eq!(Wasix::runs_module(&module).unwrap(), runs);
        }
    }
}
