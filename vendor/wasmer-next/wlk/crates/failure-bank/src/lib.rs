//! A bounded bank of hard mid-episode snapshots, sampled as episode start states.
//!
//! The trainer inserts snapshots of states where an episode failed or where the
//! policy was unsure. Workers sample from the bank, restore the snapshot, continue
//! the episode from there and report a new priority.
//!
//! Sampling is the proportional variant of Prioritized Experience Replay (Schaul et
//! al., arXiv:1511.05952). Restarting from an archive of states follows Go-Explore
//! (Ecoffet et al., arXiv:1901.10995).
//!
//! The bank never reads a snapshot. `S` is any owned snapshot, such as a
//! `wasmer_engine::WorldSlot` or an encoded checkpoint. The caller supplies its
//! digest and the bytes to charge for it.

mod tree;

use std::{
    collections::{BTreeMap, HashMap},
    ops::Deref,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};
use tree::Tree;

/// 256-bit digest of the complete world state.
pub type Digest = [u8; 32];

/// Why a state was banked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Reason {
    Failure,
    LowReward,
    ValueError,
    PolicyEntropy,
    Novelty,
}

/// Where a state came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin {
    pub episode: u64,
    pub step: u32,
    pub reason: Reason,
}

/// Which entry leaves when a limit is reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Eviction {
    /// The lowest priority, and the oldest among equals. A new state that ranks
    /// below an entry it would displace is refused instead. With `alpha` 0 all
    /// entries are equal, so the oldest leaves.
    LowestPriority,
    /// The oldest, whatever its priority.
    Oldest,
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Most entries held. Sampling tables for this many are allocated up front.
    pub capacity: usize,
    /// Most snapshot bytes held, as charged by the caller.
    pub max_bytes: u64,
    /// How strongly priority matters, from 0 (uniform) to 1 (proportional).
    pub alpha: f64,
    /// Added to every priority so that no entry becomes unreachable.
    pub epsilon: f64,
    pub eviction: Eviction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("capacity must be positive and its tables must fit in memory")]
    Capacity,
    #[error("alpha must be between 0 and 1 and epsilon positive and finite")]
    Exponent,
    #[error("priority must be finite and not negative")]
    Priority,
    #[error("beta must be between 0 and 1")]
    Beta,
    #[error("a snapshot of {bytes} bytes exceeds the budget of {max_bytes}")]
    TooLarge { bytes: u64, max_bytes: u64 },
}

/// Result of [`FailureBank::insert`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Insertion {
    Added {
        id: u64,
        evicted: usize,
    },
    /// The state was already banked. Its priority was raised if the new one is higher.
    Merged {
        id: u64,
    },
    /// The state ranked below every entry it would have displaced.
    Refused,
}

/// A snapshot whose byte charge is returned when its last handle is dropped.
#[derive(Debug)]
pub struct Banked<S> {
    snapshot: S,
    bytes: u64,
    live: Arc<AtomicU64>,
}

impl<S> Deref for Banked<S> {
    type Target = S;

    fn deref(&self) -> &S {
        &self.snapshot
    }
}

impl<S> Drop for Banked<S> {
    fn drop(&mut self) {
        self.live.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

/// One sampled start state. It stays valid if the entry is evicted meanwhile.
#[derive(Debug)]
pub struct Sample<S> {
    /// Pass to [`FailureBank::update_priority`] after the episode.
    pub id: u64,
    pub digest: Digest,
    pub origin: Origin,
    pub priority: f32,
    /// Chance of drawing this entry in one unstratified draw.
    pub probability: f64,
    /// Importance-sampling weight, at most 1. Multiply the loss by it.
    pub weight: f64,
    pub snapshot: Arc<Banked<S>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub entries: usize,
    /// Bytes of the current entries. Never above [`Config::max_bytes`].
    pub banked_bytes: u64,
    /// `banked_bytes` plus evicted snapshots that a [`Sample`] still holds.
    pub live_bytes: u64,
    pub evicted: u64,
    pub refused: u64,
}

struct Entry<S> {
    id: u64,
    digest: Digest,
    origin: Origin,
    priority: f32,
    snapshot: Arc<Banked<S>>,
}

struct State<S> {
    tree: Tree,
    slots: Vec<Option<Entry<S>>>,
    free: Vec<usize>,
    /// Slot of each entry, oldest first.
    ids: BTreeMap<u64, usize>,
    digests: HashMap<Digest, u64>,
    next_id: u64,
    bytes: u64,
    evicted: u64,
    refused: u64,
}

/// A bounded, thread-safe archive of start states. See the crate documentation.
pub struct FailureBank<S> {
    config: Config,
    live: Arc<AtomicU64>,
    state: Mutex<State<S>>,
}

impl<S> FailureBank<S> {
    pub fn new(config: Config) -> Result<Self, Error> {
        if !(0.0..=1.0).contains(&config.alpha)
            || !config.epsilon.is_finite()
            || config.epsilon <= 0.0
        {
            return Err(Error::Exponent);
        }
        if config.capacity == 0 {
            return Err(Error::Capacity);
        }
        Ok(Self {
            config,
            live: Arc::default(),
            state: Mutex::new(State {
                tree: Tree::new(config.capacity).ok_or(Error::Capacity)?,
                slots: Vec::new(),
                free: Vec::new(),
                ids: BTreeMap::new(),
                digests: HashMap::new(),
                next_id: 0,
                bytes: 0,
                evicted: 0,
                refused: 0,
            }),
        })
    }

    // No caller code runs under the lock, so a poisoned state is still whole.
    fn lock(&self) -> MutexGuard<'_, State<S>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tree_weight(&self, priority: f32) -> Result<f64, Error> {
        if !priority.is_finite() || priority < 0.0 {
            return Err(Error::Priority);
        }
        Ok((f64::from(priority) + self.config.epsilon).powf(self.config.alpha))
    }

    /// Bank a state. `bytes` is the memory this snapshot keeps alive. Charge the
    /// full size unless the caller knows how much of it is shared.
    pub fn insert(
        &self,
        digest: Digest,
        bytes: u64,
        priority: f32,
        origin: Origin,
        snapshot: S,
    ) -> Result<Insertion, Error> {
        let weight = self.tree_weight(priority)?;
        let max_bytes = self.config.max_bytes;
        if bytes > max_bytes {
            return Err(Error::TooLarge { bytes, max_bytes });
        }
        // Declared before the guard, so evicted snapshots are freed after unlocking.
        let mut removed = Vec::new();
        let mut guard = self.lock();
        let state = &mut *guard;

        if let Some(&id) = state.digests.get(&digest) {
            let slot = state.ids[&id];
            if let Some(entry) = &mut state.slots[slot]
                && priority > entry.priority
            {
                entry.priority = priority;
                entry.origin = origin;
                state.tree.set(slot, id, weight);
            }
            return Ok(Insertion::Merged { id });
        }

        // Take victims out of the indexes first. They can all return if the
        // newcomer turns out to rank below one of them.
        let mut victims = Vec::new();
        let mut freed = 0;
        while state.ids.len() >= self.config.capacity || state.bytes - freed > max_bytes - bytes {
            let oldest = state.ids.first_key_value().map(|(&id, _)| (0.0, id));
            let choice = match self.config.eviction {
                Eviction::LowestPriority => state.tree.lowest(),
                Eviction::Oldest => oldest,
            };
            let Some((rank, id)) = choice else { break };
            if rank > weight {
                for (id, slot, weight) in victims {
                    state.ids.insert(id, slot);
                    state.tree.set(slot, id, weight);
                }
                state.refused += 1;
                return Ok(Insertion::Refused);
            }
            let Some(slot) = state.ids.remove(&id) else {
                break;
            };
            victims.push((id, slot, state.tree.weight(slot)));
            state.tree.clear(slot);
            freed += state.slots[slot].as_ref().map_or(0, |e| e.snapshot.bytes);
        }
        let evicted = victims.len();
        for (_, slot, _) in victims {
            if let Some(entry) = state.slots[slot].take() {
                state.digests.remove(&entry.digest);
                removed.push(entry);
            }
            state.free.push(slot);
        }

        let id = state.next_id;
        state.next_id += 1;
        self.live.fetch_add(bytes, Ordering::Relaxed);
        let entry = Some(Entry {
            id,
            digest,
            origin,
            priority,
            snapshot: Arc::new(Banked {
                snapshot,
                bytes,
                live: Arc::clone(&self.live),
            }),
        });
        let slot = if let Some(slot) = state.free.pop() {
            state.slots[slot] = entry;
            slot
        } else {
            state.slots.push(entry);
            state.slots.len() - 1
        };
        state.tree.set(slot, id, weight);
        state.ids.insert(id, slot);
        state.digests.insert(digest, id);
        state.bytes = state.bytes - freed + bytes;
        state.evicted += evicted as u64;
        Ok(Insertion::Added { id, evicted })
    }

    /// Draw `count` start states, with replacement. Returns an empty list if the
    /// bank is empty.
    ///
    /// The total priority is split into `count` equal ranges with one draw from
    /// each. `beta` sets how fully the weights correct the sampling bias, from 0
    /// (not at all) to 1 (fully).
    ///
    /// The result depends only on the operations applied to the bank so far and on
    /// `seed`. Use a new seed for every batch.
    pub fn sample(&self, count: usize, beta: f64, seed: u64) -> Result<Vec<Sample<S>>, Error> {
        if !(0.0..=1.0).contains(&beta) {
            return Err(Error::Beta);
        }
        let mut rng = fastrand::Rng::with_seed(seed);
        let state = self.lock();
        let Some((lowest, _)) = state.tree.lowest() else {
            return Ok(Vec::new());
        };
        let total = state.tree.total();
        let samples = (0..count)
            .filter_map(|index| {
                let mass = (index as f64 + rng.f64()) / count as f64 * total;
                let slot = state.tree.find(mass);
                let entry = state.slots[slot].as_ref()?;
                let weight = state.tree.weight(slot);
                Some(Sample {
                    id: entry.id,
                    digest: entry.digest,
                    origin: entry.origin,
                    priority: entry.priority,
                    probability: weight / total,
                    // (N * P(i))^-beta divided by its maximum, which belongs to
                    // the lowest priority. N and the total cancel.
                    weight: (lowest / weight).powf(beta),
                    snapshot: Arc::clone(&entry.snapshot),
                })
            })
            .collect();
        Ok(samples)
    }

    /// Set the priority after a replayed episode. Returns `false` if the entry has
    /// been evicted since it was sampled.
    pub fn update_priority(&self, id: u64, priority: f32) -> Result<bool, Error> {
        let weight = self.tree_weight(priority)?;
        let mut guard = self.lock();
        let state = &mut *guard;
        let Some(&slot) = state.ids.get(&id) else {
            return Ok(false);
        };
        if let Some(entry) = &mut state.slots[slot] {
            entry.priority = priority;
        }
        state.tree.set(slot, id, weight);
        Ok(true)
    }

    pub fn stats(&self) -> Stats {
        let state = self.lock();
        Stats {
            entries: state.ids.len(),
            banked_bytes: state.bytes,
            live_bytes: self.live.load(Ordering::Relaxed),
            evicted: state.evicted,
            refused: state.refused,
        }
    }
}
