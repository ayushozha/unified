use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};
use wlk_failure_bank::{
    Config, Digest, Error, Eviction, FailureBank, Insertion, Origin, Reason, Stats,
};

const ORIGIN: Origin = Origin {
    episode: 7,
    step: 3,
    reason: Reason::Failure,
};

fn config(capacity: usize) -> Config {
    Config {
        capacity,
        max_bytes: u64::MAX,
        alpha: 0.6,
        epsilon: 1e-3,
        eviction: Eviction::LowestPriority,
    }
}

fn digest(key: u64) -> Digest {
    let mut digest = [0; 32];
    digest[..8].copy_from_slice(&key.to_le_bytes());
    digest
}

fn bank(config: Config) -> FailureBank<u64> {
    FailureBank::new(config).expect("valid config")
}

fn add(bank: &FailureBank<u64>, key: u64, bytes: u64, priority: f32) -> Insertion {
    bank.insert(digest(key), bytes, priority, ORIGIN, key)
        .expect("valid entry")
}

fn id(insertion: Insertion) -> u64 {
    match insertion {
        Insertion::Added { id, .. } | Insertion::Merged { id } => id,
        Insertion::Refused => panic!("refused"),
    }
}

/// Keys still in the bank, found by drawing far more often than there are entries.
fn keys(bank: &FailureBank<u64>) -> Vec<u64> {
    let mut keys: Vec<u64> = bank
        .sample(10_000, 0.0, 1)
        .expect("sample")
        .iter()
        .map(|s| **s.snapshot)
        .collect();
    keys.sort_unstable();
    keys.dedup();
    keys
}

/// Pearson's statistic for `counts` against the expected shares.
fn chi_squared(counts: &[u64], shares: &[f64]) -> f64 {
    let draws: u64 = counts.iter().sum();
    counts
        .iter()
        .zip(shares)
        .map(|(&seen, share)| {
            let expected = share * draws as f64;
            (seen as f64 - expected).powi(2) / expected
        })
        .sum()
}

#[test]
fn frequencies_follow_priorities() {
    // 99.9% point of the chi-squared distribution with 15 degrees of freedom.
    const LIMIT: f64 = 37.70;
    for alpha in [0.0, 0.6, 1.0] {
        let bank = bank(Config {
            alpha,
            ..config(16)
        });
        for key in 0..16 {
            add(&bank, key, 1, (key + 1) as f32);
        }
        let powers: Vec<f64> = (0..16)
            .map(|key| (f64::from(key + 1) + 1e-3).powf(alpha))
            .collect();
        let total: f64 = powers.iter().sum();
        let shares: Vec<f64> = powers.iter().map(|p| p / total).collect();

        // Single draws are independent, so the plain multinomial test applies.
        let mut counts = [0; 16];
        for seed in 0..200_000 {
            let drawn = bank.sample(1, 0.4, seed).expect("sample");
            let key = **drawn[0].snapshot as usize;
            assert!((drawn[0].probability - shares[key]).abs() < 1e-12);
            counts[key] += 1;
        }
        let score = chi_squared(&counts, &shares);
        assert!(score < LIMIT, "alpha {alpha}: {score} for {counts:?}");
        // The same limit must reject the wrong distribution.
        if alpha > 0.0 {
            assert!(chi_squared(&counts, &[1.0 / 16.0; 16]) > LIMIT);
        }

        // A stratified batch is at most one draw away from its share per boundary.
        let mut batch = [0_u32; 16];
        for sample in bank.sample(10_000, 0.4, 9).expect("sample") {
            batch[**sample.snapshot as usize] += 1;
        }
        for (count, share) in batch.iter().zip(&shares) {
            assert!((f64::from(*count) - share * 10_000.0).abs() <= 2.0);
        }
    }
}

#[test]
fn weights_match_the_published_formula() {
    let bank = bank(config(8));
    let priorities = [0.0_f32, 0.5, 2.0, 9.0, 40.0];
    for (key, priority) in priorities.iter().enumerate() {
        add(&bank, key as u64, 1, *priority);
    }
    let powers = priorities.map(|p| (f64::from(p) + 1e-3).powf(0.6));
    let total: f64 = powers.iter().sum();
    for beta in [0.0, 0.4, 1.0] {
        let raw = powers.map(|p| (powers.len() as f64 * p / total).powf(-beta));
        let largest = raw.iter().copied().fold(0.0, f64::max);
        let mut seen = [false; 5];
        for sample in bank.sample(5_000, beta, 3).expect("sample") {
            let key = **sample.snapshot as usize;
            seen[key] = true;
            assert!((sample.weight - raw[key] / largest).abs() < 1e-12);
            assert!(sample.weight > 0.0 && sample.weight <= 1.0);
        }
        assert_eq!(seen, [true; 5]);
    }

    // With beta 1 the weights undo the bias: every entry counts the same.
    let mut sums = [0.0; 5];
    let samples = bank.sample(200_000, 1.0, 4).expect("sample");
    let all: f64 = samples.iter().map(|s| s.weight).sum();
    for sample in &samples {
        sums[**sample.snapshot as usize] += sample.weight;
    }
    for sum in sums {
        assert!((sum / all - 0.2).abs() < 0.01, "{sums:?}");
    }
}

#[test]
fn one_seed_gives_one_batch() {
    let build = || {
        let bank = bank(config(50));
        for key in 0..80 {
            add(&bank, key, 1, (key * 37 % 41) as f32);
        }
        bank.update_priority(60, 100.0).expect("update");
        bank
    };
    let draw = |bank: &FailureBank<u64>, seed| {
        bank.sample(64, 0.5, seed)
            .expect("sample")
            .iter()
            .map(|s| (s.id, s.weight.to_bits(), s.probability.to_bits()))
            .collect::<Vec<_>>()
    };
    let (one, two) = (build(), build());
    assert_eq!(draw(&one, 11), draw(&two, 11));
    assert_eq!(draw(&one, 11), draw(&one, 11));
    assert_ne!(draw(&one, 11), draw(&one, 12));
}

#[test]
fn capacity_evicts_the_lowest_priority_then_the_oldest() {
    let bank = bank(config(3));
    for (key, priority) in [(0, 5.0), (1, 2.0), (2, 2.0)] {
        add(&bank, key, 1, priority);
    }
    assert_eq!(add(&bank, 3, 1, 1.0), Insertion::Refused);
    assert_eq!(keys(&bank), [0, 1, 2]);
    // An equal priority is accepted, and the older of the two ties leaves.
    assert_eq!(
        add(&bank, 4, 1, 2.0),
        Insertion::Added { id: 3, evicted: 1 }
    );
    assert_eq!(keys(&bank), [0, 2, 4]);
    let stats = bank.stats();
    assert_eq!((stats.evicted, stats.refused), (1, 1));
}

#[test]
fn oldest_first_ignores_priority() {
    let bank = bank(Config {
        eviction: Eviction::Oldest,
        ..config(2)
    });
    for (key, priority) in [(0, 90.0), (1, 1.0), (2, 0.0)] {
        add(&bank, key, 1, priority);
    }
    assert_eq!(keys(&bank), [1, 2]);
}

#[test]
fn byte_budget_is_never_exceeded_and_refusal_loses_nothing() {
    let bank = bank(Config {
        max_bytes: 100,
        ..config(10)
    });
    for (key, bytes, priority) in [(0, 40, 1.0), (1, 40, 5.0), (2, 20, 9.0)] {
        add(&bank, key, bytes, priority);
    }
    assert_eq!(bank.stats().banked_bytes, 100);
    // Needs both 0 and 1 to leave, but ranks below 1. Entry 0 must come back.
    assert_eq!(add(&bank, 3, 70, 3.0), Insertion::Refused);
    assert_eq!(keys(&bank), [0, 1, 2]);
    assert_eq!(bank.stats().banked_bytes, 100);
    assert!(bank.update_priority(0, 1.5).expect("still indexed"));

    assert_eq!(
        add(&bank, 4, 70, 6.0),
        Insertion::Added { id: 3, evicted: 2 }
    );
    assert_eq!(keys(&bank), [2, 4]);
    assert_eq!(bank.stats().banked_bytes, 90);
    let error = bank.insert(digest(5), 101, 99.0, ORIGIN, 5);
    assert_eq!(
        error,
        Err(Error::TooLarge {
            bytes: 101,
            max_bytes: 100
        })
    );

    let mut rng = fastrand::Rng::with_seed(5);
    for key in 10..5_000 {
        add(&bank, key, rng.u64(0..=100), rng.f32());
        let stats = bank.stats();
        assert!(stats.banked_bytes <= 100 && stats.entries <= 10);
        assert_eq!(stats.live_bytes, stats.banked_bytes);
    }
}

/// Counts how many snapshots exist.
struct Counted(Arc<AtomicUsize>);

impl Counted {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(count))
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[test]
fn eviction_frees_the_snapshot_unless_a_worker_holds_it() {
    let count = Arc::new(AtomicUsize::new(0));
    let bank = FailureBank::new(config(1)).expect("bank");
    let put = |key, priority| {
        bank.insert(digest(key), 10, priority, ORIGIN, Counted::new(&count))
            .expect("insert")
    };
    put(0, 1.0);
    let held = bank.sample(1, 1.0, 0).expect("sample").remove(0);
    put(1, 2.0);
    assert_eq!(count.load(Ordering::SeqCst), 2);
    let stats = bank.stats();
    assert_eq!((stats.banked_bytes, stats.live_bytes), (10, 20));
    // The sample outlived its entry, so its result has nowhere to go.
    assert!(!bank.update_priority(held.id, 3.0).expect("valid"));
    drop(held);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(bank.stats().live_bytes, 10);

    // Refused and duplicate snapshots are dropped at once.
    assert_eq!(put(2, 0.0), Insertion::Refused);
    assert_eq!(put(1, 0.0), Insertion::Merged { id: 1 });
    assert_eq!(count.load(Ordering::SeqCst), 1);
    drop(bank);
    assert_eq!(count.load(Ordering::SeqCst), 0);
}

#[test]
fn updated_priorities_change_the_draw() {
    let bank = bank(Config {
        alpha: 1.0,
        epsilon: 1e-9,
        ..config(4)
    });
    let solved = id(add(&bank, 0, 1, 1_000.0));
    let hard = id(add(&bank, 1, 1, 1.0));
    assert!(bank.update_priority(solved, 0.0).expect("valid"));
    assert!(bank.update_priority(hard, 8.0).expect("valid"));
    let drawn = bank.sample(1_000, 1.0, 2).expect("sample");
    assert!(drawn.iter().all(|s| s.id == hard && s.priority == 8.0));
    assert!(!bank.update_priority(99, 1.0).expect("unknown id"));
}

#[test]
fn a_repeated_state_is_kept_once_with_its_highest_priority() {
    let bank = bank(config(4));
    let first = id(add(&bank, 0, 6, 2.0));
    let later = Origin {
        episode: 8,
        step: 1,
        reason: Reason::PolicyEntropy,
    };
    for (priority, expected, origin) in [(1.0, 2.0, ORIGIN), (5.0, 5.0, later)] {
        let merged = bank.insert(digest(0), 6, priority, later, 0).expect("ok");
        assert_eq!(merged, Insertion::Merged { id: first });
        let sample = bank.sample(1, 1.0, 0).expect("sample").remove(0);
        assert_eq!((sample.priority, sample.origin), (expected, origin));
    }
    assert_eq!(bank.stats().banked_bytes, 6);
}

#[test]
fn bad_numbers_are_refused_before_any_change() {
    for alpha in [-0.1, 1.1, f64::NAN] {
        let made = FailureBank::<u64>::new(Config { alpha, ..config(1) });
        assert_eq!(made.err(), Some(Error::Exponent));
    }
    for epsilon in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let made = FailureBank::<u64>::new(Config {
            epsilon,
            ..config(1)
        });
        assert_eq!(made.err(), Some(Error::Exponent));
    }
    for capacity in [0, usize::MAX] {
        let made = FailureBank::<u64>::new(config(capacity));
        assert_eq!(made.err(), Some(Error::Capacity));
    }
    let bank = bank(config(2));
    assert!(bank.sample(4, 1.0, 0).expect("empty").is_empty());
    for priority in [f32::NAN, f32::INFINITY, -1.0] {
        assert_eq!(
            bank.insert(digest(0), 1, priority, ORIGIN, 0),
            Err(Error::Priority)
        );
        assert_eq!(bank.update_priority(0, priority), Err(Error::Priority));
    }
    assert_eq!(bank.stats(), Stats::default());
    // The largest priorities still add up to a finite total.
    add(&bank, 1, 1, f32::MAX);
    add(&bank, 2, 1, f32::MAX);
    assert_eq!(keys(&bank), [1, 2]);
    assert!(bank.sample(0, 1.0, 0).expect("none").is_empty());
    for beta in [-0.1, 1.1, f64::NAN] {
        assert_eq!(bank.sample(1, beta, 0).err(), Some(Error::Beta));
    }
}

#[test]
fn random_operations_agree_with_a_plain_list() {
    let bank = bank(Config {
        alpha: 1.0,
        max_bytes: 200,
        ..config(12)
    });
    let mut model: HashMap<u64, (u64, u64, f32)> = HashMap::new(); // id -> key, bytes, priority
    let mut rng = fastrand::Rng::with_seed(77);
    for step in 0..20_000 {
        let priority = rng.u32(0..20) as f32;
        if rng.u8(0..3) == 0 {
            let target = rng.u64(0..=step);
            let known = model.get_mut(&target).map(|e| e.2 = priority).is_some();
            assert_eq!(bank.update_priority(target, priority), Ok(known));
        } else {
            let bytes = rng.u64(1..60);
            let mut order: Vec<_> = model.iter().map(|(&id, &e)| (e.2, id, e.1)).collect();
            order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            let (mut count, mut used) = (order.len(), order.iter().map(|e| e.2).sum::<u64>());
            order.retain(|e| {
                let over = count >= 12 || used + bytes > 200;
                if over {
                    count -= 1;
                    used -= e.2;
                }
                over
            });
            let result = add(&bank, step, bytes, priority);
            if order.iter().any(|e| e.0 > priority) {
                assert_eq!(result, Insertion::Refused);
            } else {
                for victim in &order {
                    model.remove(&victim.1);
                }
                let id = id(result);
                assert_eq!(
                    result,
                    Insertion::Added {
                        id,
                        evicted: order.len()
                    }
                );
                model.insert(id, (step, bytes, priority));
            }
        }
        let stats = bank.stats();
        assert_eq!(stats.entries, model.len());
        assert_eq!(stats.banked_bytes, model.values().map(|e| e.1).sum::<u64>());
        for sample in bank.sample(2, 1.0, step).expect("sample") {
            let (key, _, priority) = model[&sample.id];
            assert_eq!((**sample.snapshot, sample.priority), (key, priority));
        }
    }
}

#[test]
fn threads_share_one_bank() {
    const THREADS: u64 = 8;
    const ROUNDS: u64 = 4_000;
    let bank = bank(Config {
        max_bytes: 3_000,
        ..config(256)
    });
    thread::scope(|scope| {
        for worker in 0..THREADS {
            let bank = &bank;
            scope.spawn(move || {
                let mut rng = fastrand::Rng::with_seed(worker);
                for round in 0..ROUNDS {
                    let key = worker * ROUNDS + round;
                    add(bank, key, rng.u64(1..30), rng.f32());
                    for sample in bank.sample(4, 0.5, key).expect("sample") {
                        // Digest and snapshot always belong together.
                        assert_eq!(sample.digest, digest(**sample.snapshot));
                        bank.update_priority(sample.id, rng.f32()).expect("valid");
                    }
                    let stats = bank.stats();
                    assert!(stats.entries <= 256 && stats.banked_bytes <= 3_000);
                }
            });
        }
    });
    let stats = bank.stats();
    assert_eq!(stats.live_bytes, stats.banked_bytes);
    assert_eq!(
        stats.entries as u64 + stats.evicted + stats.refused,
        THREADS * ROUNDS
    );
}
