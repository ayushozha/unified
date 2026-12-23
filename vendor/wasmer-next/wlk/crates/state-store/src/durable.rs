//! Single-node store: live state in memory, every change in a flushed log.
use crate::{
    Key, Lease, MAX_COMMIT, MAX_NAME, MAX_TTL, Record, StateStore, StoreError, SyncPolicy, Write,
    log::{self, BATCH_HEADER, Log, MAX_BATCH, Op},
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io,
    ops::Bound,
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use wlk_record::ledger::sync_parent;

const LOCK: &str = "LOCK";
/// Charged per change on top of its strings and value, above what encoding adds.
const OP_OVERHEAD: usize = 64;

#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum OpenError {
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Another handle or process has the store open.
    #[error("the store is open elsewhere")]
    Locked,
    /// Damage that a crash cannot explain. The log was not changed.
    #[error("the log is damaged at byte {offset}")]
    Corrupt { offset: u64 },
    #[error("not a state log, or a newer format")]
    Unsupported,
}

/// What [`DurableStore::open`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovery {
    /// There was no log, so an empty store was created.
    pub created: bool,
    pub records: usize,
    pub leases: usize,
    /// Bytes of an unfinished last batch that were removed. After a crash this
    /// is a commit that never returned success.
    pub dropped_bytes: u64,
}

struct Held {
    owner: Arc<str>,
    token: u64,
    ttl: Duration,
    deadline: Instant,
}

/// A part of the state that one unflushed change is about to replace.
#[derive(PartialEq, Eq, Hash)]
enum Slot {
    Record(Key),
    Lease(Key),
}

#[derive(Default)]
struct State {
    records: BTreeMap<Key, Record>,
    leases: HashMap<Key, Held>,
}

impl State {
    fn apply(&mut self, op: Op, now: Instant) {
        match op {
            Op::Put {
                key,
                version,
                value,
            } => {
                self.records.insert(key, Record { version, value });
            }
            Op::Delete { key } => {
                self.records.remove(&key);
            }
            Op::Acquire {
                key,
                owner,
                token,
                ttl,
            } => {
                let deadline = now + ttl;
                self.leases.insert(
                    key,
                    Held {
                        owner,
                        token,
                        ttl,
                        deadline,
                    },
                );
            }
            Op::Release { key } => {
                self.leases.remove(&key);
            }
        }
    }

    /// Everything needed to rebuild this state. Values are shared, not copied.
    fn ops(&self) -> Vec<Op> {
        let leases = self.leases.iter().map(|(key, held)| Op::Acquire {
            key: key.clone(),
            owner: held.owner.clone(),
            token: held.token,
            ttl: held.ttl,
        });
        let records = self.records.iter().map(|(key, record)| Op::Put {
            key: key.clone(),
            version: record.version,
            value: record.value.clone(),
        });
        leases.chain(records).collect()
    }

    /// Fail if a live lease keeps others away from `key`.
    fn check_free(&self, key: &Key, now: Instant) -> Result<(), StoreError> {
        match self.leases.get(key) {
            Some(held) if held.deadline > now => Err(StoreError::Held {
                key: key.clone(),
                owner: held.owner.clone(),
                remaining: held.deadline - now,
            }),
            _ => Ok(()),
        }
    }

    fn check_lease(&self, lease: &Lease, now: Instant) -> Result<(), StoreError> {
        match self.leases.get(&lease.key) {
            Some(held) if held.token == lease.token && held.deadline > now => Ok(()),
            _ => Err(StoreError::LeaseLost(lease.key.clone())),
        }
    }
}

struct Inner {
    /// Flushed changes only. This is all that readers ever see.
    state: State,
    /// Version of the last accepted change.
    revision: u64,
    /// Every change up to this version is flushed and in `state`.
    durable: u64,
    /// Accepted changes waiting for a flush, and their encoding.
    pending: Vec<Op>,
    batch: Vec<u8>,
    /// What unflushed changes will replace. Nothing else may touch these.
    in_flight: HashSet<Slot>,
    /// A thread is writing or compacting the log.
    flushing: bool,
    failed: bool,
}

/// A [`StateStore`] in one directory, open in one process at a time.
///
/// A change returns after it is written and flushed under the [`SyncPolicy`].
/// Threads that commit together share one flush. Reads come from memory, see
/// only flushed changes and do not wait for a flush.
///
/// Renewing a lease does not touch the disk. When the store is reopened, every
/// lease gets its full time again: it may last longer than asked, never shorter.
///
/// After a failed write or flush the store answers [`StoreError::Unavailable`]
/// until it is reopened, because what reached the disk is unknown.
pub struct DurableStore {
    inner: Mutex<Inner>,
    flushed: Condvar,
    /// Used only by the thread that set `flushing`.
    log: Mutex<Log>,
    /// Holds the exclusive lock while the store is open.
    _lock: File,
}

impl DurableStore {
    /// Open or create the store in `dir`. An unfinished last batch is removed
    /// and reported. Any other damage is an error and changes nothing.
    pub fn open(dir: impl AsRef<Path>, policy: SyncPolicy) -> Result<(Self, Recovery), OpenError> {
        let dir = dir.as_ref();
        if !dir.is_dir() {
            fs::create_dir_all(dir)?;
            sync_parent(dir)?;
        }
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(LOCK))?;
        lock.try_lock().map_err(|e| match e {
            fs::TryLockError::WouldBlock => OpenError::Locked,
            fs::TryLockError::Error(e) => e.into(),
        })?;
        let mut state = State::default();
        let loaded = Log::open(dir, policy, |op| state.apply(op, Instant::now()))?;
        let now = Instant::now();
        for held in state.leases.values_mut() {
            held.deadline = now + held.ttl;
        }
        let recovery = Recovery {
            created: loaded.created,
            records: state.records.len(),
            leases: state.leases.len(),
            dropped_bytes: loaded.torn,
        };
        let store = Self {
            inner: Mutex::new(Inner {
                state,
                revision: loaded.revision,
                durable: loaded.revision,
                pending: Vec::new(),
                batch: vec![0; BATCH_HEADER],
                in_flight: HashSet::new(),
                flushing: false,
                failed: false,
            }),
            flushed: Condvar::new(),
            log: Mutex::new(loaded.log),
            _lock: lock,
        };
        Ok((store, recovery))
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>, StoreError> {
        match self.inner.lock() {
            Ok(g) if !g.failed => Ok(g),
            _ => Err(StoreError::Unavailable),
        }
    }

    /// Return once every change up to `version` is flushed. The first thread
    /// to wait flushes for all of them.
    fn settle<'a>(
        &'a self,
        mut g: MutexGuard<'a, Inner>,
        version: u64,
    ) -> Result<MutexGuard<'a, Inner>, StoreError> {
        while g.durable < version {
            if g.failed {
                return Err(StoreError::InDoubt);
            }
            if g.flushing {
                g = self.flushed.wait(g).map_err(|_| StoreError::InDoubt)?;
                continue;
            }
            g = self.flush(g)?;
        }
        Ok(g)
    }

    fn flush<'a>(
        &'a self,
        mut g: MutexGuard<'a, Inner>,
    ) -> Result<MutexGuard<'a, Inner>, StoreError> {
        g.flushing = true;
        let ops = std::mem::take(&mut g.pending);
        let mut batch = std::mem::replace(&mut g.batch, vec![0; BATCH_HEADER]);
        let revision = g.revision;
        drop(g);

        let mut log = self.log.lock().map_err(|_| StoreError::InDoubt)?;
        let written = log.append(&mut batch, revision);
        let mut g = self.inner.lock().map_err(|_| StoreError::InDoubt)?;
        if written.is_ok() {
            let now = Instant::now();
            for op in ops {
                let slot = match &op {
                    Op::Put { key, .. } | Op::Delete { key } => Slot::Record(key.clone()),
                    Op::Acquire { key, .. } | Op::Release { key } => Slot::Lease(key.clone()),
                };
                g.in_flight.remove(&slot);
                g.state.apply(op, now);
            }
            g.durable = revision;
            if log.wants_compaction() {
                let live = g.state.ops();
                // The changes are safe, so let their callers go first.
                self.flushed.notify_all();
                drop(g);
                let compacted = log.compact(revision, live.into_iter());
                g = self.inner.lock().map_err(|_| StoreError::InDoubt)?;
                g.failed = compacted.is_err();
            }
        } else {
            g.failed = true;
        }
        g.flushing = false;
        self.flushed.notify_all();
        Ok(g)
    }

    /// Check and accept one change, then wait until it is flushed. `touches`
    /// lists all that `check` looks at; `size` bounds the encoded result.
    fn change(
        &self,
        touches: &[Slot],
        size: usize,
        check: impl FnOnce(&State, Instant) -> Result<(), StoreError>,
        ops: impl FnOnce(u64) -> Vec<(Slot, Op)>,
    ) -> Result<u64, StoreError> {
        let mut g = self.lock()?;
        // Wait for earlier changes to the same keys, so the check, and any
        // refusal, rests on flushed state.
        while touches.iter().any(|slot| g.in_flight.contains(slot))
            || (!g.pending.is_empty() && g.batch.len() + size > MAX_BATCH)
        {
            let version = g.revision;
            g = self
                .settle(g, version)
                .map_err(|_| StoreError::Unavailable)?;
        }
        if g.failed {
            return Err(StoreError::Unavailable);
        }
        check(&g.state, Instant::now())?;
        let version = g.revision + 1;
        let ops = ops(version);
        let start = g.batch.len();
        for (_, op) in &ops {
            if log::encode(op, &mut g.batch).is_err() {
                g.batch.truncate(start);
                return Err(StoreError::Invalid("cannot encode the change"));
            }
        }
        g.revision = version;
        for (slot, op) in ops {
            g.in_flight.insert(slot);
            g.pending.push(op);
        }
        drop(self.settle(g, version)?);
        Ok(version)
    }
}

fn check_name(name: &str) -> Result<(), StoreError> {
    if name.is_empty() || name.len() > MAX_NAME {
        return Err(StoreError::Invalid("names must be 1 to 1024 bytes long"));
    }
    Ok(())
}

fn check_key(key: &Key) -> Result<(), StoreError> {
    check_name(&key.kind)?;
    check_name(&key.name)
}

impl StateStore for DurableStore {
    fn get(&self, key: &Key) -> Result<Option<Record>, StoreError> {
        Ok(self.lock()?.state.records.get(key).cloned())
    }

    fn list(
        &self,
        kind: &str,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(Key, Record)>, StoreError> {
        let start = match after {
            Some(after) if after >= prefix => Bound::Excluded(Key::new(kind, after)),
            _ => Bound::Included(Key::new(kind, prefix)),
        };
        Ok(self
            .lock()?
            .state
            .records
            .range((start, Bound::Unbounded))
            .take_while(|(key, _)| &*key.kind == kind && key.name.starts_with(prefix))
            .take(limit)
            .map(|(key, record)| (key.clone(), record.clone()))
            .collect())
    }

    fn commit(&self, writes: &[Write], lease: Option<&Lease>) -> Result<u64, StoreError> {
        if writes.is_empty() {
            return Err(StoreError::Invalid("a commit needs at least one write"));
        }
        let (mut size, mut keys) = (0, HashSet::new());
        let mut touches = Vec::with_capacity(writes.len() * 2 + 1);
        for Write { key, value, .. } in writes {
            check_key(key)?;
            if !keys.insert(key) {
                return Err(StoreError::Invalid("a commit names the same key twice"));
            }
            let value = value.as_ref().map_or(0, |v| v.len());
            size += OP_OVERHEAD + key.kind.len() + key.name.len() + value;
            touches.push(Slot::Record(key.clone()));
            touches.push(Slot::Lease(key.clone()));
        }
        if size > MAX_COMMIT {
            return Err(StoreError::Invalid("the commit is larger than 1 MiB"));
        }
        touches.extend(lease.map(|l| Slot::Lease(l.key.clone())));
        self.change(
            &touches,
            size,
            |state, now| {
                if let Some(lease) = lease {
                    state.check_lease(lease, now)?;
                }
                for Write { key, expect, .. } in writes {
                    if lease.is_none_or(|l| l.key != *key) {
                        state.check_free(key, now)?;
                    }
                    let current = state.records.get(key).map(|r| r.version);
                    if current != *expect {
                        return Err(StoreError::Conflict {
                            key: key.clone(),
                            current,
                        });
                    }
                }
                Ok(())
            },
            |version| {
                writes
                    .iter()
                    .map(|Write { key, value, .. }| {
                        let key = key.clone();
                        let slot = Slot::Record(key.clone());
                        let op = match value.clone() {
                            Some(value) => Op::Put {
                                key,
                                version,
                                value,
                            },
                            None => Op::Delete { key },
                        };
                        (slot, op)
                    })
                    .collect()
            },
        )
    }

    fn acquire(&self, key: &Key, owner: &str, ttl: Duration) -> Result<Lease, StoreError> {
        check_key(key)?;
        check_name(owner)?;
        if ttl.is_zero() || ttl > MAX_TTL {
            return Err(StoreError::Invalid("a lease lasts from 1 ns to 24 hours"));
        }
        let owner: Arc<str> = owner.into();
        let token = self.change(
            &[Slot::Lease(key.clone())],
            OP_OVERHEAD + key.kind.len() + key.name.len() + owner.len(),
            |state, now| state.check_free(key, now),
            |token| {
                let op = Op::Acquire {
                    key: key.clone(),
                    owner: owner.clone(),
                    token,
                    ttl,
                };
                vec![(Slot::Lease(key.clone()), op)]
            },
        )?;
        Ok(Lease {
            key: key.clone(),
            owner,
            token,
            ttl,
        })
    }

    fn renew(&self, lease: &Lease) -> Result<(), StoreError> {
        let mut g = self.lock()?;
        let now = Instant::now();
        g.state.check_lease(lease, now)?;
        if let Some(held) = g.state.leases.get_mut(&lease.key) {
            held.deadline = now + held.ttl;
        }
        Ok(())
    }

    fn release(&self, lease: &Lease) -> Result<(), StoreError> {
        let key = &lease.key;
        self.change(
            &[Slot::Lease(key.clone())],
            OP_OVERHEAD + key.kind.len() + key.name.len(),
            |state, _| match state.leases.get(key) {
                Some(held) if held.token == lease.token => Ok(()),
                _ => Err(StoreError::LeaseLost(key.clone())),
            },
            |_| vec![(Slot::Lease(key.clone()), Op::Release { key: key.clone() })],
        )
        .map(drop)
    }
}

#[cfg(test)]
mod tests;
