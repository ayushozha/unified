use super::super::{BaseMemFs, Engine, Module, build_configurable_engine_and_module};
use super::*;
use std::{path::PathBuf, sync::Arc};

const TURN_FUEL: u64 = 2_000_000_000;

struct Fixture {
    engine: Engine,
    module: Module,
    fs: Arc<BaseMemFs>,
}

impl Fixture {
    fn new(metered: bool) -> Self {
        let dir = std::env::var_os("UNIFIED_OMNI_FIXTURES")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures"));
        let wasm = dir.join("python313_unmodified.wasm");
        crate::verify_unmodified_python_wasm(&wasm);
        // Never use a cached image from a different engine or fuel setting.
        let cache = tempfile::tempdir().unwrap();
        let (engine, module, _, _) = build_configurable_engine_and_module(
            &wasm,
            &cache.path().join("python.wasmu"),
            metered,
            true,
        );
        let wheel = dir.join("bridge-wheels/markupsafe");
        let fs = BaseMemFs::load_from_host_dir_with_mounts(
            &dir.join("python313-rootfs"),
            &[("/wheels/markupsafe", &wheel)],
            &[("/world/.keep", Vec::new())],
        );
        Self { engine, module, fs }
    }

    fn boot(&self, source: &str) -> (ThreadWorldPool, PooledPythonWorld) {
        let mut pool = ThreadWorldPool::new(&self.engine, &self.module);
        pool.store.set_fuel(i64::MAX as u64);
        let mut world = pool.boot_golden_master(self.fs.clone(), 2026);
        let (rc, text) = pool.try_exec_python(&mut world, source).unwrap();
        assert_eq!(rc, 0, "{text}");
        (pool, world)
    }

    fn lane(&self, source: &str) -> PythonTemplate {
        let (pool, world) = self.boot(source);
        PythonTemplate::capture(pool, world, c"handle").unwrap()
    }
}

#[test]
#[ignore = "requires the pinned OmniWorld CPython image and MarkupSafe wheel"]
fn rewind_between_turns_only() {
    let fixture = Fixture::new(true);
    let mut lane = fixture.lane(
        r#"
import builtins, os, sys
sys.path.insert(0, '/wheels')
path = '/world/private.bin'
def handle(data):
    if data:
        assert not os.path.exists(path)
        assert not hasattr(builtins, '_previous')
        assert 'markupsafe._speedups' not in sys.modules
        assert '_private_module' not in sys.modules
        import markupsafe._speedups
        builtins._previous = data
        sys.modules['_private_module'] = data
        with open(path, 'wb') as f:
            f.write(data)
    with open(path, 'rb') as f:
        assert f.read() == builtins._previous == sys.modules['_private_module']
    return builtins._previous
"#,
    );
    let sides = lane.world.side_instances.len();
    let mut output = [0; 8];
    for secret in [b"red\x00", b"blue", b"gold"] {
        let n = lane
            .turn(TURN_FUEL, |turn| {
                let n = turn.feed(secret, &mut output)?;
                assert_eq!(&output[..n], secret);
                assert!(turn.lane.world.side_instances.len() > sides);
                output.fill(0);
                turn.feed(b"", &mut output)
            })
            .unwrap();
        assert_eq!(&output[..n], secret);
        assert_eq!(lane.world.side_instances.len(), sides);
        assert!(lane.pool.store.consumed_fuel() > 0);
    }
}

#[test]
#[ignore = "requires the pinned OmniWorld CPython image"]
fn reject_unmetered() {
    let (pool, world) = Fixture::new(false).boot("def handle(x): return x");
    assert!(PythonTemplate::capture(pool, world, c"handle").is_err());
}

#[test]
#[ignore = "requires the pinned OmniWorld CPython image"]
fn discard_faulted_turns() {
    let fixture = Fixture::new(true);
    let source = r#"
def handle(data):
    if data == b'loop':
        while True:
            pass
    if data == b'fail':
        raise ValueError('failed handler')
    return data
"#;
    let mut output = [0; 8];
    for payload in [b"loop".as_slice(), b"fail", b"123456789"] {
        let mut lane = fixture.lane(source);
        assert!(
            lane.turn(1_000_000, |turn| {
                assert!(turn.feed(payload, &mut output).is_err());
                assert!(turn.feed(b"ok", &mut output).is_err());
                Ok(())
            })
            .is_err()
        );
        assert!(lane.turn(TURN_FUEL, |_| Ok(())).is_err());
    }
    let mut lane = fixture.lane(source);
    assert!(lane.turn(0, |_| Ok(())).is_err());
    let err = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = lane.turn(TURN_FUEL, |turn| -> Result<(), RuntimeError> {
            turn.feed(b"x", &mut output)?;
            panic!("interrupted owner");
        });
    }));
    assert!(err.is_err());
    assert!(lane.turn(TURN_FUEL, |_| Ok(())).is_err());
}
