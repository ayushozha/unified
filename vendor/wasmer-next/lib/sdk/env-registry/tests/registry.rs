//! Publish, resolve, load and run environments through a real directory.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tempfile::TempDir;
use wasmer_env_registry::{
    Entry, Environment, Error, Manifest, Registry, SeedPolicy, Space, Version, VersionReq,
};
use wasmer_world::{Limits, Program, Value};

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

const SOURCE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/episode");
const NAME: &str = "scalar-episode";
/// Set for the child processes of the concurrent publishing test.
const CHILD: &str = "ENV_REGISTRY_CHILD";
const CHILDREN: usize = 2;
const PER_CHILD: usize = 12;

fn author(version: &str) -> Result<Manifest<PathBuf>> {
    let mut manifest = Manifest::from_dir(SOURCE)?;
    manifest.version = Version::parse(version)?;
    Ok(manifest)
}

fn package(version: &str) -> Result<Vec<u8>> {
    Ok(author(version)?.pack(SOURCE)?.to_vec())
}

fn registry(versions: &[&str]) -> Result<(TempDir, Registry)> {
    let dir = tempfile::tempdir()?;
    let registry = Registry::create(dir.path())?;
    for version in versions {
        registry.publish(package(version)?)?;
    }
    Ok((dir, registry))
}

fn resolve(registry: &Registry, requirement: &str) -> Result<Entry> {
    Ok(registry.resolve(NAME, &VersionReq::parse(requirement)?)?)
}

fn blob(root: &Path, entry: &Entry) -> PathBuf {
    let digest = entry.digest.to_string();
    root.join("blobs/sha256")
        .join(digest.trim_start_matches("sha256:"))
}

fn index(root: &Path) -> PathBuf {
    root.join("index/sc/al").join(NAME)
}

#[test]
fn a_resolved_environment_runs_like_its_source() -> Result {
    let (dir, registry) = registry(&["1.0.0", "1.1.0"])?;
    for (requirement, expected) in [("^1", "1.1.0"), ("~1.0", "1.0.0"), ("=1.0.0", "1.0.0")] {
        assert_eq!(
            resolve(&registry, requirement)?.version.to_string(),
            expected
        );
    }

    let environment = registry.load(&resolve(&registry, "^1")?)?;
    let manifest = environment.manifest();
    assert_eq!(manifest.version, Version::new(1, 1, 0));
    assert_eq!(manifest.action, Space::Discrete { n: 4, start: 0 });
    let programs = environment.compile()?;
    let limits = Limits {
        pages: 1,
        fuel: 1000,
    };
    let path = Path::new(SOURCE).join(&author("1.1.0")?.modules["environment"]);
    let direct = Program::compile(fs::read(path)?, limits)?;

    let mut packaged = programs.environment.create();
    let mut original = direct.create();
    let seed = manifest.seed(Some(40))?;
    assert_eq!(packaged.reset_episode(seed)?, original.reset_episode(seed)?);
    for action in [1, 0, 1, 2] {
        assert_eq!(packaged.step(action)?, original.step(action)?);
    }
    assert_eq!(packaged.snapshot().memory(), original.snapshot().memory());
    // A program's identity is its source bytes, and packing turned WAT into Wasm.
    let checkpoint = dir.path().join("loose.wchk");
    original.save(&checkpoint)?;
    assert!(matches!(
        packaged.restore(&checkpoint),
        Err(wasmer_world::Error::Checkpoint(_))
    ));

    let mut verifier = programs.verifier.ok_or("no verifier")?.create();
    let mut grade = |observation| verifier.call("grade", &[Value::I32(observation)]);
    assert_eq!(&*grade(42)?, &[Value::F64(1.0)]);
    assert_eq!(&*grade(44)?, &[Value::F64(1.0 / 3.0)]);
    Ok(())
}

#[test]
fn versions_are_immutable_and_ordered() -> Result {
    let (_dir, registry) = registry(&["1.10.0", "1.9.0", "2.0.0-rc.1"])?;
    // Semantic order, not text or publishing order; pre-releases only on request.
    assert_eq!(resolve(&registry, "*")?.version, Version::new(1, 10, 0));
    assert_eq!(
        resolve(&registry, "=2.0.0-rc.1")?.version.to_string(),
        "2.0.0-rc.1"
    );
    // Build metadata does not make another version.
    for version in ["1.9.0", "1.9.0+rebuilt"] {
        assert!(matches!(
            registry.publish(package(version)?),
            Err(Error::Duplicate { .. })
        ));
    }
    assert_eq!(registry.versions(NAME)?.len(), 3);
    assert_eq!(registry.names()?.into_iter().collect::<Vec<_>>(), [NAME]);
    assert!(registry.versions("absent")?.is_empty());
    assert!(matches!(
        registry.resolve("absent", &VersionReq::STAR),
        Err(Error::NotFound { .. })
    ));
    Ok(())
}

#[test]
fn a_yanked_version_needs_an_exact_pin() -> Result {
    let (_dir, registry) = registry(&["1.0.0", "1.1.0"])?;
    let newest = Version::new(1, 1, 0);
    registry.yank(NAME, &newest, true)?;
    assert_eq!(resolve(&registry, "^1")?.version, Version::new(1, 0, 0));
    for loose in ["^1.1", ">=1.1.0", "=1.1", "=1.1.0, <2"] {
        let requirement = VersionReq::parse(loose)?;
        assert!(
            matches!(
                registry.resolve(NAME, &requirement),
                Err(Error::Yanked { .. })
            ),
            "{loose}"
        );
    }
    let pinned = resolve(&registry, "=1.1.0")?;
    assert!(pinned.yanked);
    registry.load(&pinned)?.compile()?;
    // Yanking does not free the version for different content.
    assert!(matches!(
        registry.publish(package("1.1.0")?),
        Err(Error::Duplicate { .. })
    ));

    registry.yank(NAME, &newest, false)?;
    assert_eq!(resolve(&registry, "^1")?.version, newest);
    assert!(matches!(
        registry.yank(NAME, &Version::new(9, 0, 0), true),
        Err(Error::NotFound { .. })
    ));
    Ok(())
}

#[test]
fn a_changed_blob_is_refused() -> Result {
    let (dir, registry) = registry(&["1.0.0", "1.1.0"])?;
    let entry = resolve(&registry, "=1.0.0")?;
    let path = blob(dir.path(), &entry);
    let original = fs::read(&path)?;

    let mut flipped = original.clone();
    let middle = flipped.len() / 2;
    flipped[middle] ^= 1;
    let truncated = original[..original.len() - 1].to_vec();
    let extended = [&original[..], b"\0"].concat();
    let swapped = fs::read(blob(dir.path(), &resolve(&registry, "=1.1.0")?))?;
    for bytes in [flipped, truncated, extended, swapped, Vec::new()] {
        fs::write(&path, bytes)?;
        assert!(matches!(registry.load(&entry), Err(Error::Corrupt { .. })));
    }
    fs::remove_file(&path)?;
    assert!(matches!(registry.load(&entry), Err(Error::Io { .. })));
    fs::write(&path, original)?;
    registry.load(&entry)?;
    Ok(())
}

#[test]
fn a_changed_index_is_refused() -> Result {
    let (dir, registry) = registry(&["1.0.0", "1.1.0"])?;
    let path = index(dir.path());
    let original = fs::read_to_string(&path)?;

    // Point 1.1.0 at the valid package of 1.0.0.
    let mut swapped = resolve(&registry, "=1.0.0")?;
    swapped.version = Version::new(1, 1, 0);
    assert!(matches!(
        registry.load(&swapped),
        Err(Error::Corrupt { .. })
    ));

    for bad in [
        original.replace(NAME, "another-name"),
        original.replace("\"yanked\"", "\"unknown\""),
        original[..original.len() - 9].to_owned(),
    ] {
        fs::write(&path, bad)?;
        assert!(matches!(
            registry.versions(NAME),
            Err(Error::Corrupt { .. })
        ));
        // A damaged index is reported, never overwritten.
        assert!(registry.publish(package("1.2.0")?).is_err());
    }

    fs::write(dir.path().join("config.json"), "{\"v\":2}")?;
    assert!(matches!(
        Registry::open(dir.path()),
        Err(Error::Corrupt { .. })
    ));
    assert!(matches!(
        Registry::create(dir.path()),
        Err(Error::Corrupt { .. })
    ));
    Ok(())
}

#[test]
fn unusable_environments_are_not_published() -> Result {
    let (dir, registry) = registry(&[])?;
    type Edit = fn(&mut Manifest<PathBuf>);
    let edits: [(&str, Edit); 6] = [
        ("path in name", |m| m.name = "../../escape".into()),
        ("case in name", |m| m.name = "Episode".into()),
        ("missing module", |m| m.entrypoint.module = "absent".into()),
        ("empty space", |m| {
            m.action = Space::Discrete { n: 0, start: 0 }
        }),
        ("space beyond i32", |m| {
            m.action = Space::Discrete {
                n: u64::MAX,
                start: i64::MAX,
            }
        }),
        ("missing file", |m| {
            m.modules.insert("extra".into(), "absent.wat".into());
        }),
    ];
    for (what, edit) in edits {
        let mut manifest = author("1.0.0")?;
        edit(&mut manifest);
        assert!(manifest.pack(SOURCE).is_err(), "{what}");
    }

    // These pack, but cannot run.
    let mut wrong_protocol = author("1.0.0")?;
    wrong_protocol.entrypoint.module = "verifier".into();
    let mut wrong_export = author("1.0.0")?;
    wrong_export.verifier.as_mut().ok_or("no verifier")?.export = "absent".into();
    for manifest in [wrong_protocol, wrong_export] {
        assert!(matches!(
            registry.publish(manifest.pack(SOURCE)?),
            Err(Error::World(_))
        ));
    }
    assert!(matches!(
        registry.publish("not a package"),
        Err(Error::Package(_))
    ));
    assert!(registry.names()?.is_empty());
    assert!(!dir.path().join("blobs").exists());

    let text = fs::read_to_string(Path::new(SOURCE).join("environment.toml"))?;
    fs::write(
        dir.path().join("environment.toml"),
        format!("typo = 1\n{text}"),
    )?;
    assert!(matches!(
        Manifest::from_dir(dir.path()),
        Err(Error::Manifest(_))
    ));
    Ok(())
}

#[test]
fn seeds_and_capabilities_are_enforced() -> Result {
    let (_dir, registry) = registry(&[])?;
    let mut manifest = author("1.0.0")?;
    assert!(manifest.seed(None).is_err());
    assert_eq!(manifest.seed(Some(u64::MAX))?, u64::MAX);
    manifest.seed = SeedPolicy::Fixed(7);
    assert_eq!((manifest.seed(None)?, manifest.seed(Some(7))?), (7, 7));
    assert!(manifest.seed(Some(8)).is_err());

    manifest.capabilities = ["network".to_owned()].into();
    let entry = registry.publish(manifest.pack(SOURCE)?)?;
    let environment = registry.load(&entry)?;
    assert_eq!(environment.manifest().seed, SeedPolicy::Fixed(7));
    assert!(matches!(environment.compile(), Err(Error::Capabilities(names)) if names == "network"));
    Ok(())
}

#[test]
fn packing_is_reproducible() -> Result {
    let first = package("1.0.0")?;
    // Longer than the one-second precision some timestamps have.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_eq!(first, package("1.0.0")?);
    Ok(())
}

/// The digest check runs first on load, but a hostile directory can list the
/// digest of a malformed package.
#[test]
fn malformed_packages_are_errors_not_panics() -> Result {
    let original = package("1.0.0")?;
    let accepted = |bytes: Vec<u8>| Environment::from_webc(bytes).is_ok();
    for length in 0..original.len() {
        assert!(!accepted(original[..length].to_vec()), "{length} bytes");
    }
    for position in 0..original.len() {
        for value in [0, 0x7f, 0xff, original[position] ^ 1] {
            let mut bytes = original.clone();
            bytes[position] = value;
            accepted(bytes);
        }
    }
    Ok(())
}

#[test]
fn processes_can_publish_at_once() -> Result {
    if let Some(job) = std::env::var_os(CHILD) {
        let job = job.into_string().map_err(|_| "job is not text")?;
        let (id, root) = job.split_once(':').ok_or("malformed job")?;
        let registry = Registry::create(root)?;
        for patch in 0..PER_CHILD {
            registry.publish(package(&format!("1.{id}.{patch}"))?)?;
            // Everyone also races for the same version. One must win.
            match registry.publish(package(&format!("2.0.{patch}"))?) {
                Ok(_) => println!("won"),
                Err(Error::Duplicate { .. }) => {}
                Err(e) => return Err(e.into()),
            }
        }
        return Ok(());
    }

    let dir = tempfile::tempdir()?;
    let children = (0..CHILDREN)
        .map(|id| {
            Command::new(std::env::current_exe()?)
                .args(["--exact", "processes_can_publish_at_once", "--nocapture"])
                .env(CHILD, format!("{id}:{}", dir.path().display()))
                .stdout(Stdio::piped())
                .spawn()
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    let mut wins = 0;
    for child in children {
        let output = child.wait_with_output()?;
        assert!(output.status.success());
        wins += String::from_utf8(output.stdout)?.matches("won").count();
    }
    assert_eq!(wins, PER_CHILD);

    let registry = Registry::open(dir.path())?;
    let entries = registry.versions(NAME)?;
    let unique: BTreeMap<_, _> = entries.iter().map(|e| (&e.version, &e.digest)).collect();
    assert_eq!(entries.len(), (CHILDREN + 1) * PER_CHILD);
    assert_eq!(unique.len(), entries.len());
    for entry in &entries {
        registry.load(entry)?;
    }
    assert_eq!(
        fs::read_dir(dir.path().join("blobs/sha256"))?.count(),
        entries.len()
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_read_only_directory_can_be_used() -> Result {
    use std::os::unix::fs::PermissionsExt;

    let (dir, registry) = registry(&["1.0.0"])?;
    let entry = resolve(&registry, "^1")?;
    let folders = [
        dir.path().to_owned(),
        dir.path().join("index/sc/al"),
        dir.path().join("blobs/sha256"),
    ];
    let set = |mode| {
        folders
            .iter()
            .try_for_each(|path| fs::set_permissions(path, fs::Permissions::from_mode(mode)))
    };
    // Another user must be able to read what this one published.
    for path in [index(dir.path()), blob(dir.path(), &entry)] {
        assert_eq!(fs::metadata(path)?.permissions().mode() & 0o044, 0o044);
    }
    set(0o555)?;
    let loaded = Registry::open(dir.path())
        .and_then(|registry| registry.resolve(NAME, &VersionReq::STAR))
        .and_then(|entry| registry.load(&entry));
    let refused = registry.publish(package("1.1.0")?);
    set(0o755)?;
    loaded?;
    assert!(matches!(refused, Err(Error::Io { .. })));
    Ok(())
}
