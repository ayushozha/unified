//! Optional, native-only compilation of one Wasm program shipped with the SDK.
#[cfg(feature = "embed-reactor")]
#[path = "src/reactor/compiler.rs"]
mod compiler;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rustc-check-cfg=cfg(wasmer_embedded_reactor)");
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "embed-reactor")]
    embed()?;
    Ok(())
}

#[cfg(feature = "embed-reactor")]
fn embed() -> Result<(), Box<dyn std::error::Error>> {
    use std::{env, fs, io::Read, path::PathBuf};
    use wasmer::{Module, Pages};

    println!("cargo:rerun-if-changed=src/reactor/compiler.rs");
    println!("cargo:rerun-if-env-changed=WASMER_REACTOR_WASM");
    println!("cargo:rerun-if-env-changed=WASMER_REACTOR_PAGES");
    let Some(path) = env::var_os("WASMER_REACTOR_WASM") else {
        return Ok(());
    };
    if env::var("HOST")? != env::var("TARGET")? {
        return Err("embedded reactors require a native build".into());
    }
    let path = path.into_string().map_err(|_| "invalid reactor path")?;
    if path.contains(['\r', '\n']) {
        return Err("invalid reactor path".into());
    }
    println!("cargo:rerun-if-changed={path}");
    let limit: u32 = env::var("WASMER_REACTOR_PAGES")?.parse()?;
    let pages = Pages::try_from_pages(limit).map_err(|_| "invalid reactor page limit")?;
    if limit == 0 {
        return Err("expected a positive reactor page limit".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(compiler::MAX_MODULE as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > compiler::MAX_MODULE {
        return Err("reactor exceeds the module size limit".into());
    }
    let module = Module::from_binary(&compiler::engine(pages), bytes.as_slice())?;
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing output directory")?);
    fs::write(out.join("reactor.wasm"), bytes)?;
    fs::write(out.join("reactor.wasmu"), module.serialize()?)?;
    println!("cargo:rustc-env=WASMER_EMBEDDED_PAGES={limit}");
    println!("cargo:rustc-cfg=wasmer_embedded_reactor");
    Ok(())
}
