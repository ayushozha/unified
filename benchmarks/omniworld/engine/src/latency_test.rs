use crate::{percentile_us, query_process_memory_bytes as memory};
use sha2::{Digest, Sha256};
use std::{env, fs, hint::black_box, path::PathBuf, time::Instant};

#[test]
fn separate_workloads_and_units() {
    let boot = [2.0; 9];
    let rewind = [3.0; 1000];
    let snapshot = [4.0; 10000];
    let hdr = latency_hdr!(Milliseconds: [boot], Microseconds: [rewind], Nanoseconds: [snapshot]);
    assert_eq!(hdr["boot"]["max"], 2_000_000);
    assert!(hdr["boot"]["p99.9"].is_null());
    assert_eq!(hdr["rewind"]["p99.9"], 3000);
    assert!(hdr["rewind"]["p99.99"].is_null());
    assert_eq!(hdr["snapshot"]["p99.99"], 4);
}

#[test]
#[ignore = "run via benchmarks/wlk/omni_latency.py"]
fn measure_reports() -> Result<(), &'static str> {
    let path = PathBuf::from(env::var_os("UNIFIED_TRIAL_TRACE").expect("private sample file"));
    let include_hdr = match env::var("UNIFIED_MODE").as_deref() {
        Ok("capture") => false,
        Ok("replay") => true,
        _ => return Err("unknown measurement mode"),
    };
    let (pool, world) = crate::test_world::python_world();
    if !include_hdr {
        let mut trace = Vec::with_capacity(10_000);
        for _ in 0..10_000 {
            let begin = Instant::now();
            let globals = world
                .instance
                .snapshot_mutable_globals(&pool.store)
                .expect("snapshot");
            trace.push(begin.elapsed().as_nanos() as u64);
            black_box(globals);
        }
        fs::write(&path, serde_json::to_vec(&trace).expect("serialize")).expect("private trace");
    }
    let (start_phys, start_rss) = memory();
    let begin = Instant::now();
    let raw = fs::read(path).expect("read trace");
    let trace: Vec<u64> = serde_json::from_slice(&raw).expect("durations");
    assert_eq!(trace.len(), 10_000);
    let setup = begin.elapsed().as_nanos();
    let mut digest = Sha256::new();
    digest.update(&raw);
    let mut times = Vec::new();
    for _ in 0..51 {
        let begin = Instant::now();
        let mut samples: Vec<f64> = trace.iter().map(|v| *v as f64).collect();
        samples.sort_by(f64::total_cmp);
        let prior = [0.5, 0.95, 0.99].map(|p| percentile_us(&samples, p));
        let hdr = include_hdr.then(|| latency_hdr!(Nanoseconds: [samples]));
        times.push(begin.elapsed().as_nanos());
        for value in prior {
            digest.update(value.to_le_bytes());
        }
        if let Some(report) = hdr {
            for (name, rank) in [("p99.9", 9989), ("p99.99", 9998)] {
                let estimate = report["samples"][name].as_f64().expect("tail");
                assert!((samples[rank]..=samples[rank] * 1.001).contains(&estimate));
            }
        }
    }
    let (live_phys, live_rss) = memory();
    let sha = format!("{:x}", digest.finalize());
    println!(
        "OMNI_RESULT [[{start_phys},{start_rss}],[{live_phys},{live_rss}],{setup},{times:?},\"{sha}\"]"
    );
    Ok(())
}
