use super::*;
use crate::Command;
use std::thread;

const EPISODE: &[u8] = include_bytes!("../../../tests/fixtures/episode.wat");

fn step(id: u64, action: i32) -> Event {
    Event {
        id,
        command: Command::Step(action),
    }
}

#[test]
fn a_retry_keeps_the_original_arrival_across_threads() -> Result<(), Error> {
    let mut world = World::create(EPISODE)?;
    assert!(EventQueue::timed(0).is_err());
    let events = EventQueue::timed(1)?;
    let first = step(1, 1).timestamp();
    events.push(first).expect("empty queue");
    let pending = thread::scope(|scope| {
        scope
            .spawn(|| {
                let event = step(2, 1).timestamp();
                let rejected = events.push(event).expect_err("full queue");
                assert_eq!(rejected, event);
                rejected
            })
            .join()
            .expect("producer")
    });
    assert_eq!(pending.event(), step(2, 1));
    let previous = events.process_next(&mut world).expect("first");
    assert!(matches!(previous.result?, Outcome::Step(_)));
    events.push(pending).expect("room for retry");
    let applied = events.process_next(&mut world).expect("second");
    assert_eq!(applied.id, 2);
    assert!(matches!(applied.result?, Outcome::Step(_)));
    let time = applied.timing;
    assert_eq!(time.arrival_ns, pending.arrival_ns());
    assert!(first.arrival_ns() <= time.arrival_ns);
    assert!(time.arrival_ns <= previous.timing.start_ns);
    assert!(previous.timing.finish_ns <= time.start_ns);
    assert_eq!(time.elapsed_ns(), time.wait_ns() + time.service_ns());
    assert!(events.process_next(&mut world).is_none());
    Ok(())
}

#[test]
fn trapped_events_keep_timing_and_roll_back() -> Result<(), Error> {
    let mut world = World::create(EPISODE)?;
    let failed = step(29, -1).timestamp().apply(&mut world);
    assert_eq!(failed.id, 29);
    assert!(matches!(failed.result, Err(Error::Trap(_))));
    assert!(failed.timing.arrival_ns <= failed.timing.start_ns);
    assert!(failed.timing.start_ns <= failed.timing.finish_ns);
    assert_eq!(world.episode(), (0, false));
    let next = step(30, 1).timestamp().apply(&mut world);
    assert!(next.timing.arrival_ns >= failed.timing.finish_ns);
    assert!(matches!(
        next.result?,
        Outcome::Step(crate::Step { observation: 1, .. })
    ));
    Ok(())
}

#[test]
fn equal_readings_and_overflow_are_well_defined() {
    assert_eq!(nanos(Duration::ZERO), 0);
    assert_eq!(nanos(Duration::MAX), u64::MAX);
    let same = EventTiming {
        arrival_ns: 15,
        start_ns: 15,
        finish_ns: 15,
    };
    assert_eq!(
        (same.wait_ns(), same.service_ns(), same.elapsed_ns()),
        (0, 0, 0)
    );
    let reversed = EventTiming {
        arrival_ns: 9,
        start_ns: 7,
        finish_ns: 5,
    };
    assert_eq!(
        (
            reversed.wait_ns(),
            reversed.service_ns(),
            reversed.elapsed_ns()
        ),
        (0, 0, 0)
    );
}

#[cfg(target_os = "macos")]
mod measure;
