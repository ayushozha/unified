//! Compare loading from the registry with loading loose files.
#![cfg(target_os = "macos")]

use sha2::{Digest, Sha256};
use std::{fs, path::Path, time::Instant};
use wasmer_env_registry::{Entry, Manifest, Programs, Registry, Version, VersionReq};
use wasmer_world::Program;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const SOURCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/episode");
const PAGE: usize = 65_536;

fn memory() -> [u64; 2] {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: Darwin writes into our aligned, exclusive v2 struct. Read only on success.
    let data = unsafe {
        let rc = libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V2,
            usage.as_mut_ptr().cast(),
        );
        assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
        usage.assume_init()
    };
    [data.ri_phys_footprint, data.ri_resident_size]
}

fn number(name: &str) -> Result<usize> {
    Ok(std::env::var(name)?.parse()?)
}

/// A folder with the example environment, padded with `data_pages` pages of data.
fn author(dir: &Path, data_pages: usize, wasm: bool) -> Result<Manifest<std::path::PathBuf>> {
    let mut manifest = Manifest::from_dir(SOURCE)?;
    let extension = if wasm { "wasm" } else { "wat" };
    for (name, path) in &mut manifest.modules {
        let mut text = fs::read_to_string(Path::new(SOURCE).join(&*path))?;
        if data_pages > 0 && name == "environment" {
            let memory = "(memory (export \"memory\") 1 1)";
            assert!(text.contains(memory));
            let pages = data_pages + 1;
            let data = "wasmer!!".repeat(data_pages * PAGE / 8);
            text = text.replace(
                memory,
                &format!(
                    "(memory (export \"memory\") {pages} {pages}) (data (i32.const {PAGE}) \"{data}\")"
                ),
            );
        }
        let bytes = if wasm {
            wat::parse_str(&text)?
        } else {
            text.into_bytes()
        };
        *path = format!("{name}.{extension}").into();
        fs::write(dir.join(&*path), bytes)?;
    }
    manifest.limits.pages += u32::try_from(data_pages)?;
    Ok(manifest)
}

#[test]
#[ignore = "run with benchmarks/wlk/environment_registry.py"]
fn measure_load() -> Result {
    let mode = std::env::var("REGISTRY_MODE")?;
    let repeats = number("REGISTRY_REPEATS")?;
    let dir = tempfile::tempdir()?;
    let manifest = author(dir.path(), number("REGISTRY_DATA_PAGES")?, mode != "wat")?;
    let root = dir.path().join("registry");
    // Every mode publishes, so each process has done the same work before timing.
    let entry = Registry::create(&root)?.publish(manifest.pack(dir.path())?)?;
    let requirement = VersionReq::parse("^1")?;
    let environment = dir.path().join(&manifest.modules["environment"]);
    let verifier = dir.path().join(&manifest.modules["verifier"]);

    let start = memory();
    let (mut total, mut resolve, mut load) = (vec![], vec![], vec![]);
    let mut digest = Sha256::new();
    let timer = Instant::now();
    for seed in 0..repeats as u64 {
        let begin = Instant::now();
        let programs = if mode == "registry" {
            let registry = Registry::open(&root)?;
            let entry = registry.resolve(&manifest.name, &requirement)?;
            resolve.push(begin.elapsed().as_nanos());
            let begin = Instant::now();
            let environment = registry.load(&entry)?;
            load.push(begin.elapsed().as_nanos());
            environment.compile()?
        } else {
            let compile = |path| -> Result<Program> {
                Ok(Program::compile(fs::read(path)?, manifest.limits.into())?)
            };
            Programs {
                environment: compile(&environment)?,
                verifier: Some(compile(&verifier)?),
            }
        };
        let mut world = programs.environment.create();
        total.push(begin.elapsed().as_nanos());

        // Seed 99 traps on purpose in this fixture.
        let seed = if seed == 99 { 0 } else { seed };
        digest.update(world.reset_episode(seed)?.to_le_bytes());
        for action in [1, 0, 2] {
            digest.update(format!("{:?}", world.step(action)?));
        }
    }
    let elapsed_ns = timer.elapsed().as_nanos();
    let live = memory();
    let sha256: [u8; 32] = digest.finalize().into();
    let size = entry.size;
    println!(
        r#"WLK_RESULT {{"total":{total:?},"resolve":{resolve:?},"load":{load:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"package_bytes":{size},"sha256":{sha256:?}}}"#
    );
    Ok(())
}

/// Publishing, and resolving the newest of many versions.
#[test]
#[ignore = "run with benchmarks/wlk/environment_registry.py"]
fn measure_index() -> Result {
    let repeats = number("REGISTRY_REPEATS")?;
    let versions = number("REGISTRY_VERSIONS")?;
    let dir = tempfile::tempdir()?;
    let registry = Registry::create(dir.path())?;
    let mut manifest = Manifest::from_dir(SOURCE)?;
    let mut publish = vec![];
    for patch in 0..repeats as u64 {
        manifest.version = Version::new(0, 1, patch);
        let package = manifest.pack(SOURCE)?;
        let begin = Instant::now();
        registry.publish(package)?;
        publish.push(begin.elapsed().as_nanos());
    }

    // Written directly: only resolving is timed, and it never opens a package.
    let first = registry.resolve(&manifest.name, &VersionReq::STAR)?;
    let lines = (0..versions as u64)
        .map(|minor| {
            let version = Version::new(1, minor, 0);
            serde_json::to_string(&Entry {
                version,
                ..first.clone()
            })
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    fs::write(
        dir.path().join("index/sc/al").join(&manifest.name),
        lines.join("\n"),
    )?;
    let requirement = VersionReq::parse("^1")?;
    let mut resolve = vec![];
    for _ in 0..repeats {
        let begin = Instant::now();
        let entry = registry.resolve(&manifest.name, &requirement)?;
        resolve.push(begin.elapsed().as_nanos());
        assert_eq!(entry.version, Version::new(1, versions as u64 - 1, 0));
    }
    println!(r#"WLK_RESULT {{"publish":{publish:?},"resolve":{resolve:?}}}"#);
    Ok(())
}
