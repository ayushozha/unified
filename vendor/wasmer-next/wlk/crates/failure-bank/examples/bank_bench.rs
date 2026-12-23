//! RL-26: cost of insert, sample and update against two plain samplers.
//! `bank_bench <bank|uniform|scan> <entries>` prints one JSON object with every
//! sample in nanoseconds. All three hold the same entries behind one mutex and hand
//! out the same `Arc`. Snapshots are empty, so only bookkeeping is measured.
//! Driven by `benchmarks/wlk/failure_bank.py`.

use std::{
    hint::black_box,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use wlk_failure_bank::{Config, Digest, Eviction, FailureBank, Origin, Reason};

const BATCH: usize = 64;
const MAX_SAMPLES: usize = 20_000;
/// A slow sampler stops here with fewer samples.
const TIME_LIMIT: Duration = Duration::from_secs(5);
const ALPHA: f64 = 0.6;
const BETA: f64 = 0.4;

trait Sampler {
    /// Replace one entry of a full store.
    fn insert(&mut self, key: u64, priority: f32);
    fn sample(&mut self, count: usize, seed: u64);
    fn update(&mut self, index: u64, priority: f32);
}

fn digest(key: u64) -> Digest {
    let mut digest = [0; 32];
    digest[..8].copy_from_slice(&key.to_le_bytes());
    digest
}

fn origin(key: u64) -> Origin {
    Origin {
        episode: key,
        step: 0,
        reason: Reason::Failure,
    }
}

struct Bank {
    bank: FailureBank<()>,
    next: u64,
    entries: u64,
}

impl Sampler for Bank {
    fn insert(&mut self, key: u64, priority: f32) {
        self.bank
            .insert(digest(key), 1, priority, origin(key), ())
            .expect("insert");
        self.next += 1;
    }

    fn sample(&mut self, count: usize, seed: u64) {
        black_box(self.bank.sample(count, BETA, seed).expect("sample"));
    }

    fn update(&mut self, index: u64, priority: f32) {
        // Oldest-first eviction keeps the last `entries` ids.
        let id = self.next - self.entries + index;
        assert!(self.bank.update_priority(id, priority).expect("update"));
    }
}

struct Item {
    weight: f64,
    origin: Origin,
    snapshot: Arc<()>,
}

/// A ring. `weighted` finds each draw by walking the weights, given the total for
/// free. Otherwise every entry is equally likely.
struct Ring {
    items: Mutex<(Vec<Item>, f64)>,
    next: usize,
    weighted: bool,
}

impl Sampler for Ring {
    fn insert(&mut self, key: u64, priority: f32) {
        let weight = f64::from(priority).powf(ALPHA);
        let item = Item {
            weight,
            origin: origin(key),
            snapshot: Arc::new(()),
        };
        let mut guard = self.items.lock().expect("lock");
        let (items, total) = &mut *guard;
        *total += weight - items[self.next].weight;
        items[self.next] = item;
        self.next = (self.next + 1) % items.len();
    }

    fn sample(&mut self, count: usize, seed: u64) {
        let mut rng = fastrand::Rng::with_seed(seed);
        let guard = self.items.lock().expect("lock");
        let (items, total) = &*guard;
        let drawn: Vec<_> = (0..count)
            .map(|_| {
                let index = if self.weighted {
                    let mut mass = rng.f64() * total;
                    items
                        .iter()
                        .position(|item| {
                            mass -= item.weight;
                            mass < 0.0
                        })
                        .unwrap_or(items.len() - 1)
                } else {
                    rng.usize(..items.len())
                };
                let item = &items[index];
                (item.origin, item.weight, Arc::clone(&item.snapshot))
            })
            .collect();
        drop(guard);
        black_box(drawn);
    }

    fn update(&mut self, index: u64, priority: f32) {
        let weight = f64::from(priority).powf(ALPHA);
        let mut guard = self.items.lock().expect("lock");
        let (items, total) = &mut *guard;
        let item = &mut items[index as usize];
        *total += weight - item.weight;
        item.weight = weight;
    }
}

fn time(mut run: impl FnMut(u64)) -> Vec<u128> {
    let begin = Instant::now();
    let mut samples = Vec::with_capacity(MAX_SAMPLES);
    while samples.len() < MAX_SAMPLES && begin.elapsed() < TIME_LIMIT {
        let turn = samples.len() as u64;
        let begin = Instant::now();
        run(turn);
        samples.push(begin.elapsed().as_nanos());
    }
    samples
}

fn main() {
    let mut args = std::env::args().skip(1);
    let kind = args.next().expect("bank, uniform or scan");
    let entries: usize = args.next().expect("entries").parse().expect("number");
    let mut rng = fastrand::Rng::with_seed(26);
    let mut sampler: Box<dyn Sampler> = match kind.as_str() {
        "bank" => Box::new(Bank {
            bank: FailureBank::new(Config {
                capacity: entries,
                max_bytes: u64::MAX,
                alpha: ALPHA,
                epsilon: 1e-3,
                eviction: Eviction::Oldest,
            })
            .expect("bank"),
            next: 0,
            entries: entries as u64,
        }),
        "uniform" | "scan" => Box::new(Ring {
            items: Mutex::new((
                (0..entries)
                    .map(|key| Item {
                        weight: 0.0,
                        origin: origin(key as u64),
                        snapshot: Arc::new(()),
                    })
                    .collect(),
                0.0,
            )),
            next: 0,
            weighted: kind == "scan",
        }),
        _ => panic!("expected bank, uniform or scan"),
    };
    for key in 0..entries as u64 {
        sampler.insert(key, rng.f32());
    }
    let first = entries as u64;
    let insert = time(|turn| sampler.insert(first + turn, rng.f32()));
    let single = time(|turn| sampler.sample(1, turn));
    let batch = time(|turn| sampler.sample(BATCH, turn));
    let update = time(|_| sampler.update(rng.u64(..entries as u64), rng.f32()));
    println!(
        "{{\"insert\":{insert:?},\"sample_1\":{single:?},\"sample_{BATCH}\":{batch:?},\"update\":{update:?}}}"
    );
}
