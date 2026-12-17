use super::*;
use std::{
    thread,
    time::{Duration, Instant},
};

const EPISODE: &[u8] = include_bytes!("../../tests/fixtures/episode.wat");

fn event(id: u64, command: Command) -> Event {
    Event { id, command }
}

#[test]
fn bounded_fifo_wraps_and_preserves_rejections() -> Result<(), Error> {
    assert!(EventQueue::new(0).is_err());
    assert!(EventQueue::new(MAX_BATCH_SIZE + 1).is_err());
    for cap in [1, 3, 16, MAX_BATCH_SIZE] {
        let queue = EventQueue::new(cap)?;
        for round in 0..3 {
            let request = |i| event(i as u64, Command::Step(round));
            for n in 0..cap {
                assert_eq!(queue.push(request(n)), Ok(()));
            }
            assert_eq!(queue.push(request(cap)), Err(request(cap)));
            for n in 0..cap {
                assert_eq!(queue.pop(), Some(request(n)));
            }
            assert_eq!(queue.pop(), None);
        }
    }
    Ok(())
}

#[test]
fn failure_keeps_the_origin_and_ordered_episode() -> Result<(), Error> {
    let mut world = World::create(EPISODE)?;
    let sibling = world.fork();
    let queue = EventQueue::new(8)?;
    for (id, op) in [
        (u64::MAX, Command::Reset(7)),
        (1, Command::Step(-1)),
        (2, Command::Reset(99)),
        (1, Command::Step(2)),
        (4, Command::Step(5)),
        (5, Command::Reset(11)),
        (6, Command::Step(1)),
    ] {
        queue.push(event(id, op)).expect("fits");
    }
    let mut take = || queue.process_next(&mut world).expect("next event");
    assert!(matches!(take(), (u64::MAX, Ok(Outcome::Reset(7)))));
    assert!(matches!(take(), (1, Err(Error::Trap(_)))));
    assert!(matches!(take(), (2, Err(Error::Trap(_)))));
    assert!(matches!(
        take(),
        (
            1,
            Ok(Outcome::Step(Step {
                observation: 9,
                number: 1,
                terminated: true,
                ..
            }))
        )
    ));
    assert!(matches!(take(), (4, Err(Error::ResetRequired))));
    assert!(matches!(take(), (5, Ok(Outcome::Reset(11)))));
    assert!(matches!(
        take(),
        (
            6,
            Ok(Outcome::Step(Step {
                observation: 12,
                number: 1,
                ..
            }))
        )
    ));
    assert!(queue.process_next(&mut world).is_none());
    assert_eq!(world.episode(), (1, false));
    assert_eq!(sibling.episode(), (0, false));
    Ok(())
}

#[test]
fn concurrent_producers_preserve_their_own_order() -> Result<(), Error> {
    const WRITERS: usize = 4;
    const COUNT: usize = 2048;
    let queue = EventQueue::new(7)?;
    let end = Instant::now() + Duration::from_secs(30);
    thread::scope(|scope| {
        for producer in 0..WRITERS {
            let queue = &queue;
            scope.spawn(move || {
                for n in 0..COUNT {
                    let item = event(producer as u64, Command::Step(n as i32));
                    while queue.push(item).is_err() {
                        assert!(Instant::now() < end, "stalled producer");
                        thread::yield_now();
                    }
                }
            });
        }
        let mut seen = [0; WRITERS];
        for _ in 0..WRITERS * COUNT {
            let item = loop {
                if let Some(item) = queue.pop() {
                    break item;
                }
                assert!(Instant::now() < end, "stalled receiver");
                thread::yield_now();
            };
            let n = &mut seen[item.id as usize];
            assert_eq!(item.command, Command::Step(*n));
            *n += 1;
        }
        assert_eq!(seen, [COUNT as i32; WRITERS]);
        assert!(queue.pop().is_none());
    });
    Ok(())
}

#[cfg(target_os = "macos")]
mod measure;
