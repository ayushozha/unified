use super::tests::{LIMIT, start, worker};
use crate::{Error, admission::memory_counters};
use sha2::{Digest, Sha256};
use std::{env, fs, time::Instant};

#[test]
#[ignore = "run via benchmarks/wlk/worker_recovery.py"]
fn restart() -> Result<(), Error> {
    let crash = env::var_os("WORLD_CRASH").is_some();
    let count = env::var("WORLD_EPISODES")
        .unwrap()
        .parse::<usize>()
        .unwrap();
    let initial = memory_counters()?;
    let setup = Instant::now();
    let (_dir, path, mut w) = start()?;
    let base = w.snapshot();
    let mut expected = w.fork();
    for a in [1, 1, 4, 2] {
        expected.step(a)?;
    }
    let end = expected.snapshot();
    let setup_ns = setup.elapsed().as_nanos();
    let mut samples = Vec::new();
    let mut launches = 0;
    let mut retries = 0;
    let mut digest = Sha256::new();
    for _ in 0..count {
        w.rewind(&base)?;
        w.save(&path)?;
        let t = Instant::now();
        let attempts = w.supervise(&path, 1, LIMIT, |p, i| {
            launches += 1;
            worker(
                p,
                if !crash {
                    "finish"
                } else if i == 0 {
                    "fail"
                } else {
                    "resume"
                },
            )
        })?;
        samples.push(t.elapsed().as_nanos());
        assert_eq!(attempts, u32::from(crash));
        retries += attempts;
        assert!(w.diff(&end)?.is_identical());
        let mut disk = w.fork();
        disk.restore(&path)?;
        assert!(disk.diff(&end)?.is_identical());
        digest.update(disk.snapshot().memory());
    }
    let sha: [u8; 32] = digest.finalize().into();
    println!(
        "WLK_RESULT {}",
        serde_json::json!({
            "start":initial,"live":memory_counters()?,"setup_ns":setup_ns,
            "cold":samples[0],"warm":&samples[1..],"elapsed_ns":samples[1..].iter().sum::<u128>(),
            "launches":launches,"retries":retries,"sha256":sha,"bytes":fs::metadata(path)?.len()
        })
    );
    Ok(())
}
