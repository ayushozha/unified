use super::*;
use crate::admission::memory_counters;
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    sync::{
        Barrier, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

const CAPACITY: usize = 1024;
const COUNT: usize = 1 << 20;
const STRIDE: usize = 128;
const CALLS: usize = 5001;

enum Transport<'a> {
    Locked(&'a Mutex<VecDeque<Event>>),
    Ring(&'a EventQueue),
}

impl Transport<'_> {
    fn push(&self, msg: Event) -> bool {
        match self {
            Self::Locked(lock) => {
                let mut items = lock.lock().expect("ingress");
                if items.len() == CAPACITY {
                    return false;
                }
                items.push_back(msg);
                true
            }
            Self::Ring(queue) => queue.push(msg).is_ok(),
        }
    }

    fn pop(&self) -> Option<Event> {
        match self {
            Self::Locked(lock) => lock.lock().expect("ingress").pop_front(),
            Self::Ring(queue) => queue.pop(),
        }
    }

    fn apply(&self, world: &mut World) -> Option<(u64, Result<Outcome, Error>)> {
        match self {
            Self::Locked(_) => self.pop().map(|msg| msg.apply(world)),
            Self::Ring(queue) => queue.process_next(world),
        }
    }
}

#[test]
#[ignore = "run with benchmarks/wlk/event_ingestion.py"]
fn continuous() -> Result<(), Error> {
    let ring = std::env::var_os("WORLD_RING").is_some();
    let start = memory_counters()?;
    let setup = Instant::now();
    // Borrow either queue so both measurements use the same indirection.
    let (queue, locked);
    let transport = if ring {
        queue = EventQueue::new(CAPACITY)?;
        Transport::Ring(&queue)
    } else {
        locked = Mutex::new(VecDeque::with_capacity(CAPACITY));
        Transport::Locked(&locked)
    };
    let setup_ns = setup.elapsed().as_nanos();
    let mut transit = Vec::with_capacity(COUNT / STRIDE);
    let mut digest = Sha256::new();
    let clock = Instant::now();
    let end = clock + Duration::from_secs(60);
    let stamp = || clock.elapsed().as_nanos() as u64;
    let ticks = (0..COUNT / STRIDE)
        .map(|_| AtomicU64::new(0))
        .collect::<Vec<_>>();
    let ready = Barrier::new(2);
    let (transport_ns, retries) = thread::scope(|scope| {
        let producer = scope.spawn(|| {
            let mut retries = 0_u64;
            ready.wait();
            let begin = stamp();
            for i in 0..COUNT {
                let msg = event(i as u64, Command::Step(1));
                if i.is_multiple_of(STRIDE) {
                    ticks[i / STRIDE].store(stamp(), Ordering::Relaxed);
                }
                while !transport.push(msg) {
                    retries += 1;
                    if retries.is_multiple_of(16384) {
                        assert!(Instant::now() < end);
                    }
                    std::hint::spin_loop();
                }
            }
            (begin, retries)
        });
        ready.wait();
        let mut empty = 0_u64;
        for i in 0..COUNT {
            let msg = loop {
                if let Some(item) = transport.pop() {
                    break item;
                }
                empty += 1;
                if empty.is_multiple_of(16384) {
                    assert!(Instant::now() < end);
                }
                std::hint::spin_loop();
            };
            if i.is_multiple_of(STRIDE) {
                transit.push(stamp() - ticks[i / STRIDE].load(Ordering::Relaxed));
            }
            assert_eq!(msg, event(i as u64, Command::Step(1)));
            digest.update(msg.id.to_le_bytes());
        }
        let finish = stamp();
        let (begin, retries) = producer.join().expect("producer");
        (finish - begin, retries)
    });
    assert!(transport.pop().is_none());
    let transport_memory = memory_counters()?;
    let mut world = World::create(EPISODE)?;
    assert_eq!(world.reset_episode(0)?, 0);
    let mut samples = Vec::with_capacity(CALLS);
    let mut steps = Sha256::new();
    let run = Instant::now();
    for i in 1..=CALLS {
        let begin = Instant::now();
        assert!(transport.push(event(i as u64, Command::Step(1))));
        let (ticket, result) = transport.apply(&mut world).expect("submitted event");
        samples.push(begin.elapsed().as_nanos());
        let Outcome::Step(step) = result? else {
            return Err(Error::Signature);
        };
        assert_eq!(ticket, i as u64);
        assert_eq!(step.number, ticket);
        assert_eq!(step.observation, i as i32);
        assert_eq!(step.reward, 1.0);
        assert!(!step.terminated && !step.truncated);
        steps.update(step.observation.to_le_bytes());
    }
    let elapsed_ns = run.elapsed().as_nanos();
    assert!(transport.pop().is_none());
    let live = memory_counters()?;
    let cold = samples[0];
    let warm = &samples[1..];
    let transport_sha: [u8; 32] = digest.finalize().into();
    let step_sha: [u8; 32] = steps.finalize().into();
    println!(
        "WLK_RESULT {}",
        serde_json::json!({
            "ring":ring,"count":COUNT,"capacity":CAPACITY,"transport_ns":transport_ns,
            "transport_sha":transport_sha,"step_sha":step_sha,"setup_ns":setup_ns,
            "start":start,"live":live,"transport_memory":transport_memory,"retries":retries,
            "cold":cold,"warm":warm,"elapsed_ns":elapsed_ns,"transit":transit
        })
    );
    Ok(())
}
