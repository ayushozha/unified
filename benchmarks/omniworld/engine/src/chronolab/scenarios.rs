//! Full guest episode replay. The host passes only public initialization arguments.
use super::exec;
use crate::query_process_memory_bytes as memory;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::time::Instant;

#[test]
#[ignore = "run with benchmarks/wlk/chrono_scenarios.py"]
fn measure_scenarios() -> Result<(), &'static str> {
    let rewind = match std::env::var("UNIFIED_MODE").as_deref() {
        Ok("close") => false,
        Ok("rewind") => true,
        _ => return Err("choose close or rewind"),
    };
    let input = std::env::var_os("UNIFIED_CASES").ok_or("missing case file")?;
    let manifest = std::fs::read_to_string(input).map_err(|_| "unreadable cases")?;
    if manifest.is_empty() {
        return Err("no cases");
    }
    let start = memory();
    let timer = Instant::now();
    let (mut pool, mut world) = crate::test_world::with_wheels(Some("chronolab-wheels"));
    exec(
        &mut pool,
        &mut world,
        include_str!("../../../scenario_probe.py"),
    );
    let snap = rewind.then(|| pool.snapshot_multi_instance(&world));
    let setup = timer.elapsed().as_nanos();
    let mut seen = HashSet::new();
    let mut digest = Sha256::new();
    let mut samples = Vec::new();
    for config in manifest.lines() {
        let mut result = [0; 32];
        let timer = Instant::now();
        if let Some(root) = &snap {
            pool.rewind_multi_instance(&mut world, root);
        }
        let n = pool
            .call_bytes(&mut world, c"run_scenario", config.as_bytes(), &mut result)
            .expect("active episode");
        samples.push(timer.elapsed().as_nanos());
        assert_eq!(n, result.len());
        assert!(
            seen.insert(result),
            "duplicate episode at {}",
            samples.len()
        );
        digest.update(result);
    }
    let sha = format!("{:x}", digest.finalize());
    println!(
        "OMNI_RESULT {}",
        serde_json::json!([start, memory(), setup, samples, sha])
    );
    Ok(())
}
