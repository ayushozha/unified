use super::*;
use crate::admission::memory_counters;
use sha2::{Digest, Sha256};

#[test]
#[ignore = "run with benchmarks/wlk/event_timestamps.py"]
fn record() -> Result<(), Error> {
    const COUNT: usize = 10_001;
    let timed = std::env::var_os("WORLD_TIMESTAMP").is_some();
    let start = memory_counters()?;
    let setup = Instant::now();
    let mut world = World::create(EPISODE)?;
    assert_eq!(world.reset_episode(0)?, 0);
    let plain = EventQueue::new(1)?;
    let instrumented = EventQueue::timed(1)?;
    let setup_ns = setup.elapsed().as_nanos();
    let mut times = Vec::with_capacity(COUNT);
    let mut spans = Vec::with_capacity(COUNT);
    let mut digest = Sha256::new();
    let run = Instant::now();
    for id in 1..=COUNT as u64 {
        let event = step(id, 1);
        let tick = Instant::now();
        let (ticket, output, timing) = if timed {
            instrumented.push(event.timestamp()).expect("queue empty");
            let answer = instrumented.process_next(&mut world).expect("queued");
            (answer.id, answer.result, Some(answer.timing))
        } else {
            plain.push(event).expect("queue empty");
            let (id, result) = plain.process_next(&mut world).expect("queued");
            (id, result, None)
        };
        times.push(nanos(tick.elapsed()));
        if let Some(time) = timing {
            assert!(time.arrival_ns <= time.start_ns && time.start_ns <= time.finish_ns);
            assert_eq!(time.elapsed_ns(), time.wait_ns() + time.service_ns());
        }
        spans.push(timing);
        let Outcome::Step(reply) = output? else {
            return Err(Error::Signature);
        };
        assert_eq!(
            (ticket, reply.number, reply.observation),
            (id, id, id as i32)
        );
        assert_eq!(reply.reward, 1.0);
        assert!(!reply.terminated && !reply.truncated);
        digest.update(reply.observation.to_le_bytes());
    }
    let elapsed_ns = run.elapsed().as_nanos();
    let live = memory_counters()?;
    let sha256: [u8; 32] = digest.finalize().into();
    let spans: Vec<_> = spans
        .into_iter()
        .flatten()
        .map(|time| [time.arrival_ns, time.start_ns, time.finish_ns])
        .collect();
    println!(
        "WLK_RESULT {}",
        serde_json::json!({
            "timed":timed,"setup_ns":setup_ns,"start":start,"live":live,"sha256":sha256,
            "elapsed_ns":elapsed_ns,"cold":times[0],"warm":&times[1..],"spans":spans
        })
    );
    Ok(())
}
