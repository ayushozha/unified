use super::*;
use crate::admission::memory_counters;
use sha2::{Digest, Sha256};
use std::time::Instant;

#[test]
#[ignore = "run with benchmarks/wlk/parity_frames.py"]
fn compare_inputs() -> Result<(), Error> {
    const BATCHES: u64 = 1001;
    const EPISODES: u64 = 10;
    let binary = std::env::var_os("WORLD_FRAMES").is_some();
    let start = memory_counters()?;
    let setup = Instant::now();
    let engine = program()?;
    let mut inputs = Vec::with_capacity(BATCHES as usize);
    let mut bytes = 0;
    for batch in 0..BATCHES {
        let mut input = Vec::new();
        for i in 0..EPISODES {
            let seed = 100 + batch * EPISODES + i;
            if binary {
                let mut episode = success(seed);
                if i == batch % EPISODES {
                    *episode.last_mut().expect("last step") = 0;
                }
                input.extend(episode);
            } else {
                let row = serde_json::json!({
                    "seed":seed,"initial":seed,
                    "steps":[
                        {"action":1,"observation":seed+1,"reward":1,"terminated":false,"truncated":false},
                        {"action":3,"observation":seed+4,"reward":3,"terminated":false,"truncated":i!=batch%EPISODES}
                    ]
                });
                serde_json::to_writer(&mut input, &row).expect("serialize reference");
                input.push(b'\n');
            }
        }
        bytes += input.len();
        inputs.push(input);
    }
    let setup_ns = setup.elapsed().as_nanos();
    let mut times = Vec::with_capacity(inputs.len());
    let mut digest = Sha256::new();
    let begin = Instant::now();
    for (batch, data) in inputs.iter().enumerate() {
        let op = Instant::now();
        let count = Some(EPISODES as usize);
        let report = if binary {
            engine.verify_parity_frames(data, count)?
        } else {
            engine.verify_parity(data.as_slice(), count)?
        };
        times.push(op.elapsed().as_nanos());
        assert_eq!((report.runs, report.matched, report.failed), (10, 9, 1));
        let error = report.first_mismatch.expect("first mismatch");
        assert_eq!(
            (error.run, error.step, error.field),
            (batch % EPISODES as usize + 1, 2, "truncated")
        );
        digest.update([
            report.runs as u8,
            report.matched as u8,
            report.failed as u8,
            error.run as u8,
            error.step as u8,
        ]);
    }
    let elapsed_ns = begin.elapsed().as_nanos();
    let live = memory_counters()?;
    std::hint::black_box(&inputs);
    let sha256: [u8; 32] = digest.finalize().into();
    println!(
        "WLK_RESULT {}",
        serde_json::json!({
            "binary": binary, "bytes":bytes, "setup_ns":setup_ns, "start":start, "live":live,
            "elapsed_ns":elapsed_ns, "cold":times[0], "warm":&times[1..],"sha256":sha256
        })
    );
    Ok(())
}
