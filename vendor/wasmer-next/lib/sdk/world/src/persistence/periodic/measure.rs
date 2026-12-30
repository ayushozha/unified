use crate::{Error, World, admission::memory_counters};
use sha2::{Digest, Sha256};
use std::{fs, time::Instant};

#[test]
#[ignore = "run with benchmarks/wlk/periodic_checkpoints.py"]
fn save_due_turns() -> Result<(), Error> {
    const COUNT: u64 = 4097;
    const EVERY: u64 = 16;
    let automatic = std::env::var_os("WORLD_PERIODIC").is_some();
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("episode");
    let start = memory_counters()?;
    let setup = Instant::now();
    let mut w = World::create(include_str!("../../../tests/fixtures/episode.wat"))?;
    w.reset_episode(7)?;
    let mut readback = w.fork();
    let mut run = w.checkpoint_every(EVERY, &path)?;
    let setup_ns = setup.elapsed().as_nanos();
    let mut times = Vec::with_capacity(COUNT as usize);
    let mut sizes = Vec::new();
    let mut sha = Sha256::new();
    for i in 1..=COUNT {
        let action = if i == COUNT { 2 } else { 1 };
        let now = Instant::now();
        let result = if automatic {
            run.step(action)?
        } else {
            run.world.step(action)?
        };
        times.push(now.elapsed().as_nanos());
        assert_eq!(result.number, i);
        assert_eq!(result.terminated, i == COUNT);
        assert_eq!(result.observation, 7 + i as i32 + i32::from(i == COUNT));
        sha.update(result.observation.to_le_bytes());
        if automatic && (i.is_multiple_of(EVERY) || i == COUNT) {
            sizes.push(fs::metadata(&path)?.len());
            readback.restore(&path)?;
            assert!(readback.diff(&run.world.snapshot())?.is_identical());
            if i < COUNT {
                assert_eq!(readback.step(1)?.observation, result.observation + 1);
            } else {
                assert!(matches!(readback.step(1), Err(Error::ResetRequired)));
            }
        }
    }
    assert_eq!(fs::read_dir(temp.path())?.count(), usize::from(automatic));
    let live = memory_counters()?;
    sha.update(run.world.snapshot().memory());
    let digest: [u8; 32] = sha.finalize().into();
    println!(
        "WLK_RESULT {}",
        serde_json::json!({
            "start":start,"live":live,"setup_ns":setup_ns,
            "cold":times[0],"warm":&times[1..],"elapsed_ns":times[1..].iter().sum::<u128>(),
            "sizes":sizes,"sha256":digest
        })
    );
    Ok(())
}
