//! Never attach private code or labels to the worker under evaluation.
use super::{PooledPythonWorld, ThreadWorldPool, exec, services, tools};
use crate::{
    incident::grading::{Vault, read_terminal},
    query_process_memory_bytes as memory,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::Instant;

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
    let mut vault = Vault::new(None)?;
    let case = &mut cases[0];
    tools::start(&mut pool, &mut world, case);
    let open = pool.snapshot_multi_instance(&world);
    assert!(read_terminal(&mut pool, &open).is_err());
    drop(open);
    for repair in [true, false, true] {
        prepare(&mut pool, &mut world, case, repair);
        let before = services::state(&mut pool, &mut world);
        let frozen = pool.snapshot_multi_instance(&world);
        assert_ne!(
            frozen.mem_snap.base_ptr(),
            vault.clean().mem_snap.base_ptr()
        );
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
    let mut vault = Vault::new(None)?;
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
                vault.fresh_score(&mut worker, &frozen, settings)?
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
