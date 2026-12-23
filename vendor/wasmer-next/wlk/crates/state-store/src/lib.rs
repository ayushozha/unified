//! One consistent store for records and ownership.
//!
//! [`StateStore`] keeps opaque bytes under a [`Key`]. Every write names the
//! version it replaces, so two writers can never silently overwrite each other.
//! A [`Lease`] gives one owner the right to write a key for a while. Its fencing
//! token makes the store refuse a stale owner, even one that was paused and
//! still believes it owns the key.
//!
//! [`DurableStore`] is the single-node implementation. Callers should depend on
//! the trait, which is written so that a distributed store can implement it.
//!
//! Versions and tokens follow etcd: one store-wide counter grows with every
//! change, and the value at which a lease was acquired is its token.

mod durable;
mod log;

use bincode::{Decode, Encode};
use std::{fmt, sync::Arc, time::Duration};

pub use durable::{DurableStore, OpenError, Recovery};
pub use wlk_record::ledger::SyncPolicy;

/// Longest kind, name or owner, in bytes.
pub const MAX_NAME: usize = 1024;
/// Largest commit: keys, values and a small fixed cost per write, in bytes.
pub const MAX_COMMIT: usize = 1 << 20;
/// Longest lease.
pub const MAX_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// Where a record lives: a kind (such as `world`) and a name within it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Encode, Decode)]
pub struct Key {
    pub kind: Arc<str>,
    pub name: Arc<str>,
}

impl Key {
    pub fn new(kind: impl Into<Arc<str>>, name: impl Into<Arc<str>>) -> Self {
        Self {
            kind: kind.into(),
            name: name.into(),
        }
    }
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.kind, self.name)
    }
}

/// A value and the store version that wrote it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub version: u64,
    pub value: Arc<[u8]>,
}

/// One change in a commit.
#[derive(Clone, Debug)]
pub struct Write {
    pub key: Key,
    /// The version being replaced, or `None` if the key must not exist.
    pub expect: Option<u64>,
    /// The new value, or `None` to delete the record.
    pub value: Option<Arc<[u8]>>,
}

/// Proof of ownership, returned by [`StateStore::acquire`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub key: Key,
    pub owner: Arc<str>,
    /// Fencing token. A later owner of the same key always has a larger one,
    /// so systems outside the store can also refuse a stale owner.
    pub token: u64,
    pub ttl: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// The record is not at the expected version. Nothing was written.
    #[error("{key} is at version {current:?}, not the expected one")]
    Conflict { key: Key, current: Option<u64> },
    /// Another owner has a live lease on the key. Nothing was written.
    #[error("{key} is leased to {owner} for another {remaining:?}")]
    Held {
        key: Key,
        owner: Arc<str>,
        remaining: Duration,
    },
    /// The lease expired, was released or was taken over. Nothing was written.
    #[error("the lease on {0} is no longer valid")]
    LeaseLost(Key),
    /// The request breaks a limit or contradicts itself. Nothing was written.
    #[error("invalid request: {0}")]
    Invalid(&'static str),
    /// The change may or may not have been applied. Read the state back before
    /// deciding what to do; never assume either outcome.
    #[error("the outcome of the change is unknown")]
    InDoubt,
    /// The store cannot serve requests. This request changed nothing.
    #[error("the store is unavailable")]
    Unavailable,
}

/// Versioned records and leases.
///
/// Calls block until the change is as durable as the store promises. Async
/// callers should use a thread that may block.
pub trait StateStore: Send + Sync {
    /// The current record, or `None`.
    fn get(&self, key: &Key) -> Result<Option<Record>, StoreError>;

    /// Up to `limit` records of `kind` whose names start with `prefix`, in name
    /// order. Pass the last name of one page as `after` to read the next. A
    /// page is consistent; separate pages may see different states.
    fn list(
        &self,
        kind: &str,
        prefix: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<(Key, Record)>, StoreError>;

    /// Apply every write or none, and return the version they all get.
    ///
    /// With a lease, the commit is refused unless that lease is still valid. A
    /// key under a live lease can be written only with that lease.
    fn commit(&self, writes: &[Write], lease: Option<&Lease>) -> Result<u64, StoreError>;

    /// Take ownership of `key` for `ttl`. The record itself need not exist.
    ///
    /// An owner that tracks the end of its lease should count from before the
    /// call, so it never believes it owns the key for longer than the store does.
    fn acquire(&self, key: &Key, owner: &str, ttl: Duration) -> Result<Lease, StoreError>;

    /// Restart the lease's time. Owners should renew well before `ttl` ends.
    fn renew(&self, lease: &Lease) -> Result<(), StoreError>;

    /// Give up ownership at once.
    fn release(&self, lease: &Lease) -> Result<(), StoreError>;
}
