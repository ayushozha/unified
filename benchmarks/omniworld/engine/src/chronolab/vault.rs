//! Never attach private code or labels to the worker under evaluation.
use super::{PooledPythonWorld, ThreadWorldPool, exec, services, tools};
use crate::{py_vm::MultiInstanceWorldSnapshot, query_process_memory_bytes as memory};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Instant;

fn read_terminal(
    pool: &mut ThreadWorldPool,
    frozen: &MultiInstanceWorldSnapshot,
) -> Result<Value, String> {
    let mut view = pool.fork_multi_instance_world(frozen, 0);
    let inspect = concat!(
        include_str!("../../../chronolab_inspect.py"),
        "\ndef export_public(_): return collect_report(episode)\n"
    );
    let result = (|| {
        let (code, _) = pool
            .try_exec_python(&mut view, inspect)
            .map_err(|e| e.to_string())?;
        if code != 0 {
            return Err("could not open read-only evidence".into());
        }
        let mut data = [0_u8; crate::py_vm::CMD_BUF_CAP];
        let n = pool
            .call_bytes(&mut view, c"export_public", &[], &mut data)
            .map_err(|e| e.to_string())?;
        serde_json::from_slice(&data[..n]).map_err(|e| e.to_string())
    })();
    drop(view);
    pool.store.reclaim();
    result
}

pub(crate) struct Vault {
    pool: ThreadWorldPool,
    world: PooledPythonWorld,
    clean: MultiInstanceWorldSnapshot,
}

impl Vault {
    pub(crate) fn new() -> Result<Self, String> {
        let (mut pool, mut world) = crate::test_world::service_world();
        let bootstrap = concat!(
            "import sys\nsys.path.insert(0,'/testing')\n",
            include_str!("../../../chronolab_verifier.py"),
            "\nfrom guest_pytest import run_suite\n"
        );
        let (code, reason) = pool
            .try_exec_python(&mut world, bootstrap)
            .map_err(|e| e.to_string())?;
        if code != 0 {
            return Err(format!("private interpreter bootstrap failed: {reason}"));
        }
        let clean = pool.snapshot_multi_instance(&world);
        Ok(Self { pool, world, clean })
    }

    fn check(
        pool: &mut ThreadWorldPool,
        world: &mut PooledPythonWorld,
        input: &[u8],
    ) -> Result<Value, String> {
        let mut output = [0_u8; 1024];
        let n = pool
            .call_bytes(world, c"evaluate", input, &mut output)
            .map_err(|e| e.to_string())?;
        serde_json::from_slice(&output[..n]).map_err(|e| e.to_string())
    }

    pub(crate) fn score(
        &mut self,
        worker: &mut ThreadWorldPool,
        frozen: &MultiInstanceWorldSnapshot,
        settings: &Value,
    ) -> Result<Value, String> {
        let report = read_terminal(worker, frozen)?;
        let input = serde_json::to_vec(&(settings, report)).map_err(|e| e.to_string())?;
        self.pool
            .rewind_multi_instance(&mut self.world, &self.clean);
        Self::check(&mut self.pool, &mut self.world, &input)
    }
}

fn prepare(
    pool: &mut ThreadWorldPool,
    world: &mut PooledPythonWorld,
    case: &mut Value,
    repair: bool,
) {
    case["initial"]["settings"]["damaged"] = json!(true);
    case["initial"]["settings"]["horizon"] = json!(8);
    tools::start(pool, world, case);
    let edit = if repair {
        tools::patch(case)
    } else {
        "<python>observe()</python>".to_owned()
    };
    for command in [
        "<python>reconcile()</python>",
        "<python>settle()</python>",
        "<python>filter()</python>",
        &edit,
        "<submit/>",
    ] {
        let report = tools::turn(pool, world, command, false);
        assert_eq!(report["ok"], true, "{report}");
    }
}

#[test]
#[ignore = "requires the verified guest and public cases"]
fn private_grades() -> Result<(), String> {
    let (mut pool, mut world, mut cases) = services::setup();
    let mut vault = Vault::new()?;
    let case = &mut cases[0];
    tools::start(&mut pool, &mut world, case);
    let open = pool.snapshot_multi_instance(&world);
    assert!(read_terminal(&mut pool, &open).is_err());
    drop(open);
    for repair in [true, false, true] {
        prepare(&mut pool, &mut world, case, repair);
        let before = services::state(&mut pool, &mut world);
        let frozen = pool.snapshot_multi_instance(&world);
        assert_ne!(frozen.mem_snap.base_ptr(), vault.clean.mem_snap.base_ptr());
        let result = vault.score(&mut pool, &frozen, &case["initial"]["settings"])?;
        let again = vault.score(&mut pool, &frozen, &case["initial"]["settings"])?;
        assert_eq!(result, again);
        assert_eq!(result["valid"], true, "{result}");
        assert_eq!(result["ledger"], true, "{result}");
        assert!(
            result["auc"].as_f64().is_some_and(|x| x >= 0.85),
            "{result}"
        );
        assert_eq!(result["services"], repair, "{result}");
        assert_eq!(result["reward"], if repair { 2.0 } else { 1.4 });
        assert_eq!(services::state(&mut pool, &mut world), before);
        let names = exec(
            &mut pool,
            &mut world,
            "print(json.dumps(sorted(globals())),flush=True)\nassert app.book.db.execute('PRAGMA query_only').fetchone()==(0,)",
        );
        for private in ["PRIVATE_TESTS", "model_auc", "evaluate", "export_public"] {
            assert!(!names.contains(private));
        }
    }
    Ok(())
}

#[test]
#[ignore = "run with chrono_grades.py"]
fn measure_grades() -> Result<(), String> {
    let fork = match std::env::var("UNIFIED_MODE").as_deref() {
        Ok("fork") => true,
        Ok("rewind") => false,
        _ => return Err("expected fork or rewind".into()),
    };
    let first = memory();
    let timer = Instant::now();
    let (mut worker, mut world, mut cases) = services::setup();
    let mut vault = Vault::new()?;
    let setup = timer.elapsed().as_nanos();
    let mut samples = Vec::new();
    let mut digest = Sha256::new();
    for case in &mut cases {
        for repair in [false, true] {
            prepare(&mut worker, &mut world, case, repair);
            let settings = &case["initial"]["settings"];
            let frozen = worker.snapshot_multi_instance(&world);
            let timer = Instant::now();
            let result = if fork {
                let report = read_terminal(&mut worker, &frozen)?;
                let input = serde_json::to_vec(&(settings, report)).map_err(|e| e.to_string())?;
                let mut fresh = vault.pool.fork_multi_instance_world(&vault.clean, 0);
                let result = Vault::check(&mut vault.pool, &mut fresh, &input)?;
                drop(fresh);
                vault.pool.store.reclaim();
                result
            } else {
                vault.score(&mut worker, &frozen, settings)?
            };
            samples.push(timer.elapsed().as_nanos());
            assert_eq!(result["valid"], true);
            assert_eq!(result["ledger"], true);
            assert_eq!(result["services"], repair);
            digest.update(result.to_string());
        }
    }
    let sha = format!("{:x}", digest.finalize());
    println!(
        "OMNI_RESULT {}",
        json!([first, memory(), setup, samples, sha])
    );
    Ok(())
}
