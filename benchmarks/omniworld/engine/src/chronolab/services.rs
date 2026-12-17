//! Exercise live application updates inside a real fitted interpreter.
use super::actions::{ACTIONS, RECORD, STEPS};
use super::{PooledPythonWorld, ThreadWorldPool, exec};
use crate::query_process_memory_bytes as memory;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Instant;

const START: &str = r#"
import sys,json
import numpy as np
sys.path.insert(0,"/testing")
from chronolab_services import Services,load_service
from chronolab_contract import SERVICE_PATHS
def open_case(data):
    global app
    if 'app' in globals():
        app.close()
    app=Services(**json.loads(data))
    return b"ready"
def replace_source(data):
    app.patch(*json.loads(data))
    return b"changed"
def dispatch(data):
    if data[0]:
        for path in SERVICE_PATHS:
            operation=load_service(path)
            app.functions[operation.__name__]=operation
    return app.step_bytes(data[1:])
def service_state():
    choices=[app._sale(150,2),app._accept(np.array([0.4,0.6])).tolist()]
    return json.dumps([app.files(),app.book.snapshot(),app.stream.fingerprint(),list(app.pending),app.observe(),choices],sort_keys=True,allow_nan=False)
"#;

pub(super) fn setup() -> (ThreadWorldPool, PooledPythonWorld, Vec<Value>) {
    let path = std::env::var_os("UNIFIED_SERVICE_CASES").expect("use chrono_services.py");
    let fixtures = std::fs::read(path).expect("cases");
    let cases: Vec<Value> = serde_json::from_slice(&fixtures).expect("manifest");
    assert_eq!(cases.len(), 9);
    let (mut pool, mut world) = crate::test_world::service_world(None);
    exec(&mut pool, &mut world, START);
    (pool, world, cases)
}

pub(super) fn send(
    pool: &mut ThreadWorldPool,
    world: &mut PooledPythonWorld,
    name: &std::ffi::CStr,
    payload: &Value,
) -> bool {
    let input = serde_json::to_vec(payload).expect("input");
    let mut buf = [0; 16];
    pool.call_bytes(world, name, &input, &mut buf).is_ok()
}

pub(super) fn state(pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld) -> String {
    exec(pool, world, "print(service_state(),flush=True)")
}

fn check(pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld, success: bool) {
    let report = exec(
        pool,
        world,
        "print(json.dumps(app.run_pytest()),flush=True)",
    );
    let result: Value = serde_json::from_str(&report).expect("public pytest result");
    assert_eq!(result["collected"], 3, "{report}");
    assert_eq!(result["errors"], 0, "{report}");
    assert_eq!(result["skipped"], 0, "{report}");
    assert_eq!(result["complete"], success, "{report}");
    assert_eq!(result["failed"], u8::from(!success), "{report}");
}

#[test]
#[ignore = "requires both verified wheel mounts and the public incidents"]
fn active_services() {
    let (mut pool, mut world, cases) = setup();
    for (i, case) in cases.into_iter().enumerate() {
        println!("incident {} {}", i + 1, case["edit"][0]);
        assert!(send(&mut pool, &mut world, c"open_case", &case["initial"]));
        let initial = state(&mut pool, &mut world);
        let bad = json!([case["edit"][0], "def incomplete("]);
        assert!(!send(&mut pool, &mut world, c"replace_source", &bad));
        assert!(!send(
            &mut pool,
            &mut world,
            c"replace_source",
            &json!(["/app/unknown.py", ""])
        ));
        assert_eq!(state(&mut pool, &mut world), initial);
        check(&mut pool, &mut world, false);
        let snapshot = pool.snapshot_multi_instance(&world);
        let mut child = pool.fork_multi_instance_world(&snapshot, 0);
        assert!(send(
            &mut pool,
            &mut child,
            c"replace_source",
            &case["edit"]
        ));
        check(&mut pool, &mut child, true);
        let advance = "app.step(1)\napp.step(2)\nassert app.ticks==2";
        exec(&mut pool, &mut child, advance);
        let repaired = state(&mut pool, &mut child);
        assert_eq!(state(&mut pool, &mut world), initial);
        exec(&mut pool, &mut world, advance);
        let broken = state(&mut pool, &mut world);
        let choices =
            |s: &str| serde_json::from_str::<Value>(s).expect("read decisions")[5].clone();
        assert_ne!(choices(&broken), choices(&repaired));
        assert_eq!(choices(&repaired), json!([450, [true, false]]));
        pool.rewind_multi_instance(&mut child, &snapshot);
        assert_eq!(state(&mut pool, &mut child), initial);
        exec(&mut pool, &mut child, advance);
        assert_eq!(state(&mut pool, &mut child), broken);
        drop(child);
        pool.store.reclaim();
    }
}

#[test]
#[ignore = "run with chrono_services.py"]
fn measure_services() -> Result<(), &'static str> {
    let refresh = match std::env::var("UNIFIED_MODE").as_deref() {
        Ok("reload") => 1,
        Ok("cache") => 0,
        _ => return Err("select cache or reload"),
    };
    let start = memory();
    let timer = Instant::now();
    let (mut pool, mut world, mut cases) = setup();
    let case = &mut cases[0];
    case["initial"]["settings"]["horizon"] = json!(STEPS);
    assert!(send(&mut pool, &mut world, c"open_case", &case["initial"]));
    assert!(send(
        &mut pool,
        &mut world,
        c"replace_source",
        &case["edit"]
    ));
    let setup = timer.elapsed().as_nanos();
    let mut samples = Vec::new();
    let mut digest = Sha256::new();
    for turn in 0..STEPS {
        let mut frame = [0; RECORD];
        let timer = Instant::now();
        let n = pool
            .call_bytes(
                &mut world,
                c"dispatch",
                &[refresh, (turn % ACTIONS) as u8],
                &mut frame,
            )
            .expect("live step");
        samples.push(timer.elapsed().as_nanos());
        assert_eq!(n, frame.len());
        assert_eq!(usize::from(frame[1]), turn + 1);
        assert_eq!(frame[0] & 3, if turn + 1 == STEPS { 2 } else { 0 });
        digest.update(frame);
    }
    digest.update(state(&mut pool, &mut world));
    let sha = format!("{:x}", digest.finalize());
    println!(
        "OMNI_RESULT {}",
        json!([start, memory(), setup, samples, sha])
    );
    Ok(())
}
