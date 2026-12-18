//! Shared loader for verified interpreter, service and test fixtures.
use super::{BaseMemFs, PooledPythonWorld, ThreadWorldPool, build_engine_and_module};
use std::path::{Path, PathBuf};

#[cfg(test)]
pub(crate) fn python_world() -> (ThreadWorldPool, PooledPythonWorld) {
    with_wheels(None)
}

#[cfg(test)]
pub(crate) fn with_wheels(wheels: Option<&str>) -> (ThreadWorldPool, PooledPythonWorld) {
    build(wheels, false, None)
}

pub(crate) fn service_world(cache: Option<&Path>) -> (ThreadWorldPool, PooledPythonWorld) {
    build(Some("chronolab-wheels"), true, cache)
}

/// The verified fixture directory: `UNIFIED_OMNI_FIXTURES` or the repository copy.
pub(crate) fn fixtures_dir() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    std::env::var_os("UNIFIED_OMNI_FIXTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("../../../fixtures"))
}

fn build(
    wheels: Option<&str>,
    services: bool,
    cache: Option<&Path>,
) -> (ThreadWorldPool, PooledPythonWorld) {
    let dir = fixtures_dir();
    let cache = cache.unwrap_or(&dir);
    let wasm = dir.join("python313_unmodified.wasm");
    crate::verify_unmodified_python_wasm(&wasm);
    let (engine, module, _, _) =
        build_engine_and_module(&wasm, &cache.join("python313_unmodified_wasmer8.wasmu"));
    let wheel_path = wheels.map(|name| dir.join(name));
    let mut mounts = Vec::new();
    if let Some(path) = wheel_path.as_deref() {
        mounts.push(("/wheels", path));
    }
    let testing = dir.join("testing-wheels");
    let mut modules = vec![(
        "/world/omniworld_core.py",
        include_bytes!("../../omniworld_core.py").to_vec(),
    )];
    if wheels == Some("chronolab-wheels") {
        modules.extend([
            (
                "/world/chronolab_contract.py",
                include_bytes!("../../chronolab_contract.py").to_vec(),
            ),
            (
                "/world/chronolab.py",
                include_bytes!("../../chronolab.py").to_vec(),
            ),
            (
                "/world/chronolab_ledger.py",
                include_bytes!("../../chronolab_ledger.py").to_vec(),
            ),
            (
                "/world/chronolab_env.py",
                include_bytes!("../../chronolab_env.py").to_vec(),
            ),
        ]);
    }
    if services {
        assert!(
            testing.join("pytest").is_dir(),
            "prepare the testing wheel mount"
        );
        mounts.push(("/testing", testing.as_path()));
        modules.extend([
            (
                "/world/chronolab_tools.py",
                include_bytes!("../../chronolab_tools.py").to_vec(),
            ),
            (
                "/world/chronolab_services.py",
                include_bytes!("../../chronolab_services.py").to_vec(),
            ),
            (
                "/world/guest_pytest.py",
                include_bytes!(
                    "../../../../vendor/wasmer-next/lib/sdk/rl-python/images/guest_pytest.py"
                )
                .to_vec(),
            ),
        ]);
    }
    let fs =
        BaseMemFs::load_from_host_dir_with_mounts(&dir.join("python313-rootfs"), &mounts, &modules);
    let mut pool = if wheels.is_some() {
        let cache =
            wasmer_engine::ContentAddressedArtifactCache::open(cache.join("extension-cache"), None)
                .expect("private compiled wheel cache");
        let extensions = crate::py_vm::SharedDylinkCache::with_artifact_cache(&engine, cache);
        ThreadWorldPool::new_with_dylink(&engine, &module, extensions)
    } else {
        ThreadWorldPool::new(&engine, &module)
    };
    let world = pool.boot_golden_master(fs, 20261215);
    (pool, world)
}
