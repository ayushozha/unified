//! Native tests share the same verified bytecode and base filesystem as the benchmark.
use super::{BaseMemFs, PooledPythonWorld, ThreadWorldPool, build_engine_and_module};
use std::path::PathBuf;

pub(crate) fn python_world() -> (ThreadWorldPool, PooledPythonWorld) {
    with_wheels(None)
}

pub(crate) fn with_wheels(wheels: Option<&str>) -> (ThreadWorldPool, PooledPythonWorld) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::var_os("UNIFIED_OMNI_FIXTURES")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("../../../fixtures"));
    let wasm = dir.join("python313_unmodified.wasm");
    crate::verify_unmodified_python_wasm(&wasm);
    let (engine, module, _, _) =
        build_engine_and_module(&wasm, &dir.join("python313_unmodified_wasmer8.wasmu"));
    let wheel_path = wheels.map(|name| dir.join(name));
    let mount = wheel_path.as_deref().map(|path| ("/wheels", path));
    let mut modules = vec![(
        "/world/omniworld_core.py",
        include_bytes!("../../omniworld_core.py").to_vec(),
    )];
    if wheels == Some("chronolab-wheels") {
        modules.extend([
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
    let fs = BaseMemFs::load_from_host_dir_with_mounts(
        &dir.join("python313-rootfs"),
        mount.as_slice(),
        &modules,
    );
    let mut pool = if wheels.is_some() {
        let cache =
            wasmer_engine::ContentAddressedArtifactCache::open(dir.join("extension-cache"), None)
                .expect("private compiled wheel cache");
        let extensions = crate::py_vm::SharedDylinkCache::with_artifact_cache(&engine, cache);
        ThreadWorldPool::new_with_dylink(&engine, &module, extensions)
    } else {
        ThreadWorldPool::new(&engine, &module)
    };
    let world = pool.boot_golden_master(fs, 20261215);
    (pool, world)
}
