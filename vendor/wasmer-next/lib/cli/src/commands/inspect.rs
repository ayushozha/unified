use std::path::PathBuf;

use crate::backend::RuntimeOptions;
use anyhow::{Context, Result};
use bytesize::ByteSize;
use clap::Parser;
use wasmer::*;
use wasmer_types::target::Target;

#[derive(Debug, Parser)]
/// The options for the `wasmer validate` subcommand
pub struct Inspect {
    /// File to validate as WebAssembly
    #[clap(name = "FILE")]
    path: PathBuf,

    #[clap(flatten)]
    rt: RuntimeOptions,
}

impl Inspect {
    /// Runs logic for the `validate` subcommand
    pub fn execute(&self) -> Result<()> {
        self.inner_execute()
            .context(format!("failed to inspect `{}`", self.path.display()))
    }

    fn inner_execute(&self) -> Result<()> {
        let mut module_contents = std::fs::read(&self.path)?;
        let iswasm = is_wasm(&module_contents);

        if !iswasm {
            if self.path.extension().and_then(|e| e.to_str()) == Some("wat") {
                module_contents = wat2wasm(&module_contents)
                    .map_err(|e| anyhow::anyhow!("Cannot convert WAT to WASM: {e}"))?
                    .to_vec();
            } else {
                anyhow::bail!("The input file is not a valid WebAssembly binary or WAT file");
            }
        }

        let engine = self
            .rt
            .get_engine_for_module(&module_contents, &Target::default())?;

        let module_len = module_contents.len();
        let module = Module::new(&engine, module_contents)?;
        outln!(
            "Backend used to parse the module: {}",
            engine.deterministic_id()
        );

        outln!("Type: {}", if !iswasm { "wat" } else { "wasm" });
        outln!("Size: {}", ByteSize(module_len as _));
        outln!("Imports:");
        outln!("  Functions:");
        for f in module.imports().functions() {
            outln!("    \"{}\".\"{}\": {}", f.module(), f.name(), f.ty());
        }
        outln!("  Memories:");
        for f in module.imports().memories() {
            outln!("    \"{}\".\"{}\": {}", f.module(), f.name(), f.ty());
        }
        outln!("  Tables:");
        for f in module.imports().tables() {
            outln!("    \"{}\".\"{}\": {}", f.module(), f.name(), f.ty());
        }
        outln!("  Globals:");
        for f in module.imports().globals() {
            outln!("    \"{}\".\"{}\": {}", f.module(), f.name(), f.ty());
        }
        outln!("  Tags:");
        for f in module.imports().tags() {
            outln!("    \"{}\".\"{}\": {}", f.module(), f.name(), f.ty());
        }
        outln!("Exports:");
        outln!("  Functions:");
        for f in module.exports().functions() {
            outln!("    \"{}\": {}", f.name(), f.ty());
        }
        outln!("  Memories:");
        for f in module.exports().memories() {
            outln!("    \"{}\": {}", f.name(), f.ty());
        }
        outln!("  Tables:");
        for f in module.exports().tables() {
            outln!("    \"{}\": {}", f.name(), f.ty());
        }
        outln!("  Globals:");
        for f in module.exports().globals() {
            outln!("    \"{}\": {}", f.name(), f.ty());
        }
        outln!("  Tags:");
        for f in module.exports().tags() {
            outln!("    \"{}\": {}", f.name(), f.ty());
        }
        Ok(())
    }
}
