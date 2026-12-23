//! Bank states from failing OmniWorld episodes and start later episodes there (RL-26).
use crate::{
    PY_BRIDGE_SETUP, StepOut, parse_obs_csv,
    py_vm::{PySlotContext, PyWorldExecutor, ThreadWorldPool},
    query_process_memory_bytes as memory, world_fixture,
};
use sha2::{Digest as _, Sha256};
use std::{collections::VecDeque, thread, time::Instant};
use wasmer_engine::{
    Engine, WorldSlot, compute_slot_memory_group_digest, compute_world_state_digest,
};
use wlk_failure_bank::{
    Config, Digest, Eviction, FailureBank, Insertion, Origin, Reason, Sample, Stats,
};

type Slot = WorldSlot<PySlotContext>;
type Bank = FailureBank<Slot>;

const HORIZON: usize = 40;
/// A failing episode is banked as it was this many turns before the end.
const LEAD: usize = 4;
const ACTIONS: usize = 8;

/// A warm interpreter and the state every episode is reset to.
struct Runner {
    exec: PyWorldExecutor,
    clean: Slot,
    /// Off only to measure what the extra fork saves.
    fork_after_hash: bool,
}

struct Failure {
    seed: u64,
    actions: Vec<usize>,
    /// Turns already taken in the banked state.
    step: usize,
    last: StepOut,
    end: Digest,
}

fn digest(slot: &Slot) -> Digest {
    let context = slot.context().encode().expect("encode context");
    compute_world_state_digest(&compute_slot_memory_group_digest(slot), &context)
}

/// Upper bound: all committed memory, the function tables and the encoded files and
/// kernel state. Pages shared with other snapshots are charged in full.
fn charge(slot: &Slot) -> u64 {
    let context = slot.context().encode().expect("encode context").len();
    let tables: usize = slot
        .group()
        .tables()
        .iter()
        .map(|table| size_of_val(table.entries()))
        .sum();
    (slot.used_pages().bytes().0 + tables + context) as u64
}

impl Runner {
    fn new() -> Self {
        let (pool, world) = world_fixture::python_world();
        let mut exec = pool.into_world_executor(world);
        let (code, out) = exec.exec_python(PY_BRIDGE_SETUP);
        assert_eq!(code, 0, "setup failed: {out}");
        let clean = exec.checkpoint_slot();
        Self {
            exec,
            clean,
            fork_after_hash: true,
        }
    }

    /// A second worker with its own store. It must share the first one's compiled
    /// module: a slot only mounts on an executor that holds the same `Module`.
    fn peer(engine: &Engine, clean: &Slot) -> Self {
        let module = &clean.modules().expect("modules")[0];
        let files = clean.context().kernel.base_fs.clone();
        Self {
            exec: ThreadWorldPool::new(engine, module).into_blank_world_executor(files),
            clean: clean.clone(),
            fork_after_hash: true,
        }
    }

    fn reset(&mut self, seed: u64) {
        self.exec.mount_slot(&self.clean);
        let (code, out) = self.exec.exec_python(&format!("_boot({seed},1,{HORIZON})"));
        assert_eq!(code, 0, "reset failed: {out}");
    }

    fn step(&mut self, action: usize) -> StepOut {
        let (code, out) = self.exec.exec_python(&format!("_step({action})"));
        assert_eq!(code, 0, "step failed: {out}");
        let line = out
            .lines()
            .find_map(|l| l.strip_prefix("ST|"))
            .expect("step line");
        let fields: Vec<&str> = line.split('|').collect();
        StepOut {
            reward: fields[0].parse().expect("reward"),
            done: fields[1] == "1",
            bankrupt: fields[2] == "1",
            crisis: fields[3] == "1",
            equity: fields[4].parse().expect("equity"),
            obs: parse_obs_csv(fields[5]),
        }
    }

    /// Play random actions. If the company goes bankrupt, bank the state from
    /// `LEAD` turns earlier. Returns the failure if a new state was banked.
    fn episode(&mut self, bank: &Bank, seed: u64) -> Option<Failure> {
        let mut rng = fastrand::Rng::with_seed(seed);
        let mut recent = VecDeque::new();
        let mut actions = Vec::new();
        self.reset(seed);
        loop {
            recent.push_back(self.exec.checkpoint_slot());
            if recent.len() > LEAD {
                recent.pop_front();
            }
            actions.push(rng.usize(0..ACTIONS));
            let last = self.step(actions[actions.len() - 1]);
            if !last.done {
                continue;
            }
            if !last.bankrupt || actions.len() <= LEAD {
                return None;
            }
            let slot = recent.pop_front()?;
            let step = actions.len() - LEAD;
            let origin = Origin {
                episode: seed,
                step: step as u32,
                reason: Reason::Failure,
            };
            let key = digest(&slot);
            // Hashing mapped every page of `slot` into this process, and Darwin
            // counts shared pages once per mapping. Bank a fresh copy-on-write fork,
            // whose pages are not counted until they are read.
            let slot = if self.fork_after_hash {
                slot.fork_cow().expect("fork")
            } else {
                slot
            };
            let added = bank
                .insert(key, charge(&slot), 1.0, origin, slot)
                .expect("insert");
            let end = digest(&self.exec.checkpoint_slot());
            return matches!(added, Insertion::Added { .. }).then_some(Failure {
                seed,
                actions,
                step,
                last,
                end,
            });
        }
    }

    fn restore(&mut self, sample: &Sample<Slot>) {
        self.exec.mount_slot(&sample.snapshot);
    }
}

fn bank(capacity: usize) -> Bank {
    FailureBank::new(Config {
        capacity,
        max_bytes: 8 << 30,
        alpha: 0.6,
        epsilon: 1e-3,
        eviction: Eviction::LowestPriority,
    })
    .expect("bank")
}

fn fill(runner: &mut Runner, bank: &Bank, count: usize) -> Vec<Failure> {
    let failures: Vec<_> = (0..200)
        .filter_map(|seed| runner.episode(bank, seed))
        .take(count)
        .collect();
    assert_eq!(failures.len(), count, "too few failing episodes");
    failures
}

fn find<'a>(failures: &'a [Failure], sample: &Sample<Slot>) -> &'a Failure {
    failures
        .iter()
        .find(|f| f.seed == sample.origin.episode)
        .expect("banked episode")
}

#[test]
#[ignore = "needs the CPython fixture; run with UNIFIED_OMNI_FIXTURES set"]
fn failing_episodes_become_start_states() {
    let bank = bank(6);
    let mut collector = Runner::new();
    let failures = fill(&mut collector, &bank, 6);
    let stats = bank.stats();
    assert_eq!(stats.entries, 6);
    assert_eq!(stats.live_bytes, stats.banked_bytes);

    let engine = collector.exec.executor.store().engine().clone();
    let clean = &collector.clean;

    // Restore on another thread, in another store, as a separate worker would.
    let rescued = thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let mut runner = Runner::peer(&engine, clean);
            let mut rescued = 0;
            for sample in bank.sample(12, 0.4, 26).expect("sample") {
                let failure = find(&failures, &sample);
                assert_eq!(sample.origin.step as usize, failure.step);

                runner.restore(&sample);
                assert_eq!(digest(&runner.exec.checkpoint_slot()), sample.digest);

                // The recorded actions lead to the same bankruptcy, bit for bit.
                let (rest, mut last) = (&failure.actions[failure.step..], None);
                for (turn, &action) in rest.iter().enumerate() {
                    let out = runner.step(action);
                    assert_eq!(out.done, turn + 1 == rest.len());
                    last = Some(out);
                }
                assert_eq!(last, Some(failure.last));
                assert_eq!(digest(&runner.exec.checkpoint_slot()), failure.end);

                // Other actions explore a new future. The banked state is intact.
                runner.restore(&sample);
                assert_eq!(digest(&runner.exec.checkpoint_slot()), sample.digest);
                let mut bankrupt = false;
                for turn in 0..LEAD {
                    // Draw credit, then run lean.
                    let out = runner.step(if turn == 0 { 5 } else { 7 });
                    bankrupt = out.bankrupt;
                    if out.done {
                        break;
                    }
                }
                rescued += usize::from(!bankrupt);
                let priority = if bankrupt { 1.0 } else { 0.1 };
                assert!(bank.update_priority(sample.id, priority).expect("valid"));
            }
            rescued
        });
        worker.join().expect("worker")
    });
    assert!(rescued > 0, "no alternative future avoided bankruptcy");

    // Every byte charged for a snapshot comes back.
    let held = bank.sample(1, 1.0, 1).expect("sample").remove(0);
    let bytes = charge(&held.snapshot);
    let live = std::sync::Arc::downgrade(&held.snapshot);
    drop((held, bank));
    assert!(live.upgrade().is_none() && bytes > 0);
}

/// One process per `UNIFIED_MODE`. `bank` samples and restores, `reset` opens a
/// new episode, `replay` opens one and repeats the actions up to the hard state.
/// With the suffix `-step` the timer also covers the first turn after it.
#[test]
#[ignore = "run with benchmarks/wlk/failure_bank.py"]
fn restore_latency() {
    const ENTRIES: usize = 32;
    let mode = std::env::var("UNIFIED_MODE").expect("mode");
    let (mode, stepping) = match mode.strip_suffix("-step") {
        Some(mode) => (mode, true),
        None => (mode.as_str(), false),
    };
    let count: usize = std::env::var("UNIFIED_SAMPLES")
        .expect("samples")
        .parse()
        .expect("count");
    let start = memory();
    let begin = Instant::now();
    let bank = bank(ENTRIES);
    let mut runner = Runner::new();
    let failures = fill(&mut runner, &bank, ENTRIES);
    let setup = begin.elapsed().as_nanos();
    let mut state = Sha256::new();
    let mut samples = Vec::with_capacity(count);
    for seed in 0..count as u64 {
        // Every mode visits the same entries in the same order.
        let failure = find(&failures, &bank.sample(1, 0.4, seed).expect("sample")[0]);
        let action = failure.actions[failure.step];
        let begin = Instant::now();
        match mode {
            "bank" => {
                let sample = bank.sample(1, 0.4, seed).expect("sample");
                runner.restore(&sample[0]);
            }
            "reset" => runner.reset(failure.seed),
            "replay" => {
                runner.reset(failure.seed);
                for &action in &failure.actions[..failure.step] {
                    runner.step(action);
                }
            }
            other => panic!("unknown mode {other}"),
        }
        let mut elapsed = begin.elapsed();
        let out = runner.step(action);
        if stepping {
            elapsed = begin.elapsed();
        }
        samples.push(elapsed.as_nanos());
        state.update(format!("{out:?}"));
    }
    let live = memory();
    let turns: usize = failures.iter().map(|f| f.step).sum();
    eprintln!("mean prefix {} turns", turns as f64 / ENTRIES as f64);
    let sha = format!("{:x}", state.finalize());
    println!(
        "OMNI_RESULT {}",
        serde_json::json!([start, live, setup, samples, sha])
    );
}

/// Bytes in host pages that differ from the clean state, over all banked snapshots.
/// The process counters cannot show this: they count a shared page once per mapping
/// that has read it, and miss a page that no mapping has read.
fn changed_bytes(clean: &Slot, bank: &Bank) -> usize {
    let page = wasmer_engine::host_page_size();
    let clean = clean.memory().as_slice();
    let mut seen = std::collections::HashSet::new();
    let mut bytes = 0;
    for sample in bank.sample(10_000, 0.0, 0).expect("sample") {
        if seen.insert(sample.id) {
            let pages = sample.snapshot.memory().as_slice().chunks(page).enumerate();
            bytes += pages
                .filter(|(i, data)| clean.get(i * page..(i + 1) * page) != Some(*data))
                .count()
                * page;
        }
    }
    assert_eq!(seen.len(), bank.stats().entries);
    bytes
}

/// Memory of a full bank, and what dropping it gives back. `UNIFIED_MODE` is `forked`
/// or `hashed`, which banks the very mapping that was read to compute the digest.
#[test]
#[ignore = "run with benchmarks/wlk/failure_bank.py"]
fn retained_memory() {
    const ENTRIES: usize = 64;
    let mut runner = Runner::new();
    runner.fork_after_hash = match std::env::var("UNIFIED_MODE").expect("mode").as_str() {
        "forked" => true,
        "hashed" => false,
        other => panic!("unknown mode {other}"),
    };
    // Warm up so that the interpreter's own growth is not counted.
    fill(&mut runner, &bank(ENTRIES), ENTRIES);
    let empty = memory();
    let bank = bank(ENTRIES);
    fill(&mut runner, &bank, ENTRIES);
    let full = memory();
    let stats: Stats = bank.stats();
    let changed = changed_bytes(&runner.clean, &bank);
    drop(bank);
    let freed = memory();
    println!(
        "BANK_MEMORY {}",
        serde_json::json!({
            "entries": stats.entries, "banked_bytes": stats.banked_bytes,
            "changed_bytes": changed,
            "empty": empty, "full": full, "after_drop": freed
        })
    );
}
