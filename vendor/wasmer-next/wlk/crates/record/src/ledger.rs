//! Durable, append-only record of host actions that a rewind cannot undo.
//!
//! The ledger is owned by the host and lives outside every guest image, so
//! rewinding or forking a world never removes or duplicates an entry. Each
//! frame carries a chained SHA-256 (or HMAC-SHA256 with a host key) and every
//! payload is a leaf of an RFC 9162 Merkle tree, so one entry can be proven
//! with `O(log n)` hashes against a saved [`Head`].
//!
//! Appends are durable when they return: concurrent callers share one write
//! and one flush (group commit). A torn final batch is trimmed on open; any
//! other damage is reported and the file is left untouched. Removing the most
//! recent unanchored entries looks like a crash; compare against a saved head.
use super::{CallbackError, Recorder, Reply};
use bincode::{
    Decode, Encode,
    config::{Configuration, Limit, standard},
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::Path,
    sync::{Condvar, Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
use wlk_syscalls::TaskId;

/// A SHA-256 digest.
pub type Hash = [u8; 32];

const MAGIC: &[u8; 8] = b"WLKL\x01\0\0\0";
const HASH: usize = 32;
const LEN: usize = 4;
/// Largest encoded record. Names are bounded by [`MAX_NAME`].
const MAX_PAYLOAD: usize = 4096;
/// Bytes one flush may write. A crash can only tear the last unsynced batch,
/// so a longer invalid suffix is reported as damage instead of trimmed.
const MAX_BATCH: usize = 1 << 20;
/// Longest agent, branch or tool name, in bytes.
pub const MAX_NAME: usize = 256;
const GENESIS: Hash = [0; HASH];
const DECODE: Configuration<
    bincode::config::LittleEndian,
    bincode::config::Varint,
    Limit<MAX_PAYLOAD>,
> = standard().with_limit::<MAX_PAYLOAD>();

/// How an append reaches storage before it returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncPolicy {
    /// Flush the device cache: `F_FULLFSYNC` on Apple, `fdatasync` on Linux.
    Full,
    /// Hand data to the device without a cache flush: plain `fsync` on Apple,
    /// `fdatasync` on Linux. Survives a process crash, not always power loss.
    Os,
    /// Write only. Survives a process crash, not an OS crash. For tests.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LedgerError {
    Io(io::ErrorKind),
    /// Another handle or process holds the writer lock.
    Locked,
    /// A complete frame whose chain does not match: edited, not torn.
    Tampered {
        offset: u64,
    },
    /// Damage that a crash cannot explain. The file was not changed.
    Corrupt {
        offset: u64,
    },
    Unsupported,
    /// A name or record exceeds its bound.
    Limit,
    /// An earlier write or flush failed. Reopen to recover.
    Poisoned,
    UnknownIntent,
    AlreadyResolved,
    OutOfRange,
}

impl From<io::Error> for LedgerError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

/// Identity of one irreversible call. `call_hash` is [`call_hash`] with the
/// agent as scope, so it equals the AGT-22 cassette's `Idempotency-Key` for
/// the same agent, turn, tool and request. AGT-16 can deduplicate by
/// `(agent, turn, call_hash)`; the ledger keys on all four.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Encode, Decode)]
pub struct EffectKey {
    pub agent: String,
    pub branch: String,
    pub turn: u64,
    pub call_hash: Hash,
}

impl EffectKey {
    pub fn new(agent: &str, branch: &str, turn: u64, tool: &str, request: &[u8]) -> Self {
        Self {
            agent: agent.into(),
            branch: branch.into(),
            turn,
            call_hash: call_hash(agent.as_bytes(), turn, tool.as_bytes(), request),
        }
    }
}

/// SHA-256 of `u32 len | scope | u64 turn | u32 len | tool | u32 len | request`,
/// all little-endian: the same digest as `wasmer_rl.cassette.call_key`. Lengths
/// frame each field, so moving bytes between fields changes the key. Fields
/// longer than `u32::MAX` are refused by [`SideEffectLedger::begin`].
pub fn call_hash(scope: &[u8], turn: u64, tool: &[u8], request: &[u8]) -> Hash {
    let frame = |h: &mut Sha256, data: &[u8]| {
        h.update(u32::try_from(data.len()).unwrap_or(u32::MAX).to_le_bytes());
        h.update(data);
    };
    let mut h = Sha256::new();
    frame(&mut h, scope);
    h.update(turn.to_le_bytes());
    frame(&mut h, tool);
    frame(&mut h, request);
    h.finalize().into()
}

/// What the provider reported. `NotDispatched` closes an intent whose call
/// was refused before the provider ran.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Status {
    Value,
    Exception,
    Missing,
    Cancelled,
    NotDispatched,
}

impl<B> From<&Reply<B>> for Status {
    fn from(reply: &Reply<B>) -> Self {
        match reply {
            Reply::Value(_) => Self::Value,
            Reply::Exception(_) => Self::Exception,
            Reply::Missing => Self::Missing,
            Reply::Cancelled => Self::Cancelled,
        }
    }
}

/// One ledger entry. Its sequence number is its position in the file.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode)]
pub enum Record {
    /// Synced before the provider runs.
    Intent {
        key: EffectKey,
        tool: String,
        request_hash: Hash,
        unix_nanos: u64,
    },
    /// Synced after the provider returns.
    Outcome {
        intent: u64,
        status: Status,
        reply_hash: Hash,
        unix_nanos: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectState {
    /// The provider may or may not have acted. Reconcile; never retry blindly.
    InDoubt,
    Completed(Status),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recorded {
    New(u64),
    Existing { seq: u64, state: EffectState },
}

/// Durable checkpoint, like a CT tree head. Keep it outside the ledger file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub size: u64,
    pub root: Hash,
    pub chain: Hash,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proof {
    pub index: u64,
    pub size: u64,
    pub leaf: Hash,
    pub path: Vec<Hash>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recovery {
    pub entries: u64,
    /// Bytes of a torn final batch removed on open.
    pub dropped_bytes: u64,
    pub in_doubt: Vec<u64>,
}

/// Read-only audit result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Audit {
    pub records: Vec<Record>,
    pub head: Head,
    pub torn_bytes: u64,
}

/// HMAC-SHA256 (RFC 2104) with the padded key states computed once.
#[derive(Clone)]
struct Mac {
    inner: Sha256,
    outer: Sha256,
}

impl Mac {
    fn new(key: &Hash) -> Self {
        let mut ipad = [0x36; 64];
        let mut opad = [0x5c; 64];
        for (i, k) in key.iter().enumerate() {
            ipad[i] ^= k;
            opad[i] ^= k;
        }
        Self {
            inner: Sha256::new_with_prefix(ipad),
            outer: Sha256::new_with_prefix(opad),
        }
    }
}

fn link(mac: Option<&Mac>, prev: &Hash, payload: &[u8]) -> Hash {
    match mac {
        Some(mac) => {
            let mut inner = mac.inner.clone();
            inner.update(prev);
            inner.update(payload);
            let mut outer = mac.outer.clone();
            outer.update(inner.finalize());
            outer.finalize().into()
        }
        None => {
            let mut h = Sha256::new_with_prefix(prev);
            h.update(payload);
            h.finalize().into()
        }
    }
}

/// RFC 9162 leaf hash of an encoded record.
pub fn leaf_hash(payload: &[u8]) -> Hash {
    let mut h = Sha256::new_with_prefix([0u8]);
    h.update(payload);
    h.finalize().into()
}

fn node_hash(left: &Hash, right: &Hash) -> Hash {
    let mut h = Sha256::new_with_prefix([1u8]);
    h.update(left);
    h.update(right);
    h.finalize().into()
}

/// Largest power of two strictly below `n` (`n >= 2`).
fn split(n: u64) -> u64 {
    1 << (63 - (n - 1).leading_zeros())
}

/// Complete, aligned power-of-two subtrees: `levels[h][i]` covers leaves
/// `i << h .. (i + 1) << h`. About two hashes per entry.
#[derive(Default)]
struct Tree {
    levels: Vec<Vec<Hash>>,
}

impl Tree {
    fn len(&self) -> u64 {
        self.levels.first().map_or(0, |l| l.len() as u64)
    }

    fn push(&mut self, leaf: Hash) {
        let mut node = leaf;
        let mut height = 0;
        loop {
            if self.levels.len() == height {
                self.levels.push(Vec::new());
            }
            let level = &mut self.levels[height];
            level.push(node);
            let n = level.len();
            if n % 2 == 1 {
                return;
            }
            node = node_hash(&level[n - 2], &level[n - 1]);
            height += 1;
        }
    }

    /// Merkle tree hash of leaves `lo..hi`, where `lo` is aligned to the
    /// left split as in RFC 9162, so every left child is stored.
    fn mth(&self, lo: u64, hi: u64) -> Hash {
        let n = hi - lo;
        if n == 0 {
            return Sha256::digest([]).into();
        }
        if n.is_power_of_two() {
            let h = n.trailing_zeros() as usize;
            return self.levels[h][(lo >> h) as usize];
        }
        let k = split(n);
        node_hash(&self.mth(lo, lo + k), &self.mth(lo + k, hi))
    }

    fn path(&self, m: u64, lo: u64, hi: u64, out: &mut Vec<Hash>) {
        let n = hi - lo;
        if n <= 1 {
            return;
        }
        let k = split(n);
        if m < k {
            self.path(m, lo, lo + k, out);
            out.push(self.mth(lo + k, hi));
        } else {
            self.path(m - k, lo + k, hi, out);
            out.push(self.mth(lo, lo + k));
        }
    }
}

/// RFC 9162 section 2.1.3.2.
pub fn verify_inclusion(proof: &Proof, root: &Hash) -> bool {
    if proof.index >= proof.size {
        return false;
    }
    let (mut f, mut s) = (proof.index, proof.size - 1);
    let mut r = proof.leaf;
    for p in &proof.path {
        if s == 0 {
            return false;
        }
        if f & 1 == 1 || f == s {
            r = node_hash(p, &r);
            while f & 1 == 0 && f != 0 {
                f >>= 1;
                s >>= 1;
            }
        } else {
            r = node_hash(&r, p);
        }
        f >>= 1;
        s >>= 1;
    }
    s == 0 && &r == root
}

// Short-lived stack value. Boxing would allocate once per entry on recovery.
#[allow(clippy::large_enum_variant)]
enum Frame<'a> {
    Valid {
        payload: &'a [u8],
        record: Record,
        chain: Hash,
        size: usize,
    },
    Torn,
    Mismatch,
    Undecodable,
}

fn decode_record(payload: &[u8]) -> Option<Record> {
    match bincode::decode_from_slice::<Record, _>(payload, DECODE) {
        Ok((record, used)) if used == payload.len() => Some(record),
        _ => None,
    }
}

fn frame_at<'a>(rest: &'a [u8], prev: &Hash, mac: Option<&Mac>) -> Frame<'a> {
    let Some(len) = rest.get(..LEN) else {
        return Frame::Torn;
    };
    let len = u32::from_le_bytes([len[0], len[1], len[2], len[3]]) as usize;
    if len == 0 || len > MAX_PAYLOAD || rest.len() < LEN + len + HASH {
        return Frame::Torn;
    }
    let payload = &rest[LEN..LEN + len];
    let stored = &rest[LEN + len..LEN + len + HASH];
    let chain = link(mac, prev, payload);
    let record = decode_record(payload);
    match record {
        Some(record) if stored == chain => Frame::Valid {
            payload,
            record,
            chain,
            size: LEN + len + HASH,
        },
        None if stored == chain => Frame::Undecodable,
        // Unflushed blocks read back as zeros. Data present with a wrong
        // non-zero chain is an edit.
        Some(_) if stored != GENESIS => Frame::Mismatch,
        _ => Frame::Torn,
    }
}

struct Scan {
    good: u64,
    chain: Hash,
    torn: u64,
}

/// Bytes read per refill while scanning. The window never holds more than
/// this plus one frame, so opening a large ledger does not copy the file.
const CHUNK: usize = 1 << 20;
const MAX_FRAME: usize = LEN + MAX_PAYLOAD + HASH;

/// Stream `total` bytes from `src`, which is positioned at the start.
fn scan(
    mut src: impl Read,
    total: u64,
    mac: Option<&Mac>,
    mut visit: impl FnMut(u64, &[u8], Record) -> Result<(), LedgerError>,
) -> Result<Scan, LedgerError> {
    let mut magic = [0; MAGIC.len()];
    if total < MAGIC.len() as u64 || src.read_exact(&mut magic).is_err() || &magic != MAGIC {
        return Err(LedgerError::Unsupported);
    }
    let (mut off, mut chain, mut seq) = (MAGIC.len() as u64, GENESIS, 0);
    let (mut window, mut at) = (Vec::with_capacity(CHUNK + MAX_FRAME), 0);
    while off < total {
        // Hold a whole frame, or everything up to the end of the file.
        let need = (total - off).min(MAX_FRAME as u64) as usize;
        if window.len() - at < need {
            window.drain(..at);
            at = 0;
            let want = (total - off).min((CHUNK + MAX_FRAME) as u64) as usize;
            let have = window.len();
            window.resize(want, 0);
            src.read_exact(&mut window[have..])?;
        }
        match frame_at(&window[at..], &chain, mac) {
            Frame::Valid {
                payload,
                record,
                chain: next,
                size,
            } => {
                visit(seq, payload, record).map_err(|e| match e {
                    LedgerError::Corrupt { .. } => LedgerError::Corrupt { offset: off },
                    e => e,
                })?;
                chain = next;
                off += size as u64;
                at += size;
                seq += 1;
            }
            Frame::Torn if total - off <= MAX_BATCH as u64 => {
                return Ok(Scan {
                    good: off,
                    chain,
                    torn: total - off,
                });
            }
            Frame::Mismatch => return Err(LedgerError::Tampered { offset: off }),
            Frame::Torn | Frame::Undecodable => {
                return Err(LedgerError::Corrupt { offset: off });
            }
        }
    }
    Ok(Scan {
        good: off,
        chain,
        torn: 0,
    })
}

/// Recomputed state shared by open and audit. Checks that each outcome
/// closes exactly one earlier intent and that keys are unique.
#[derive(Default)]
struct Book {
    tree: Tree,
    /// SHA-256 of the encoded key, to keep the index small.
    keys: HashMap<Hash, u64>,
    intents: Vec<u64>,
    outcomes: HashMap<u64, Status>,
}

fn key_id(key: &EffectKey) -> Result<Hash, LedgerError> {
    let bytes = bincode::encode_to_vec(key, standard()).map_err(|_| LedgerError::Limit)?;
    Ok(Sha256::digest(bytes).into())
}

impl Book {
    fn apply(&mut self, seq: u64, payload: &[u8], record: &Record) -> Result<(), LedgerError> {
        match record {
            Record::Intent { key, .. } => {
                if self.keys.insert(key_id(key)?, seq).is_some() {
                    return Err(LedgerError::Corrupt { offset: seq });
                }
                self.intents.push(seq);
            }
            Record::Outcome { intent, status, .. } => {
                if self.intents.binary_search(intent).is_err()
                    || self.outcomes.insert(*intent, *status).is_some()
                {
                    return Err(LedgerError::Corrupt { offset: seq });
                }
            }
        }
        self.tree.push(leaf_hash(payload));
        Ok(())
    }

    fn state(&self, seq: u64) -> EffectState {
        self.outcomes
            .get(&seq)
            .map_or(EffectState::InDoubt, |s| EffectState::Completed(*s))
    }

    fn in_doubt(&self) -> Vec<u64> {
        self.intents
            .iter()
            .copied()
            .filter(|s| !self.outcomes.contains_key(s))
            .collect()
    }
}

struct Inner {
    book: Book,
    chain: Hash,
    /// Entries assigned a sequence number.
    next: u64,
    /// Entries written and flushed under the policy.
    durable: u64,
    durable_chain: Hash,
    pending: Vec<u8>,
    /// The buffer written by the last flush, kept so steady-state appends
    /// never allocate: the two buffers swap on every flush.
    spare: Vec<u8>,
    flushing: bool,
    failed: bool,
}

/// Host-owned and shared by every world that may act outside. Not `Clone`;
/// wrap in an `Arc`. Appends block for one flush; async callers should use
/// a blocking-capable thread.
pub struct SideEffectLedger {
    file: File,
    policy: SyncPolicy,
    mac: Option<Mac>,
    inner: Mutex<Inner>,
    flushed: Condvar,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

/// Flush `file` as `policy` asks.
pub fn sync(file: &File, policy: SyncPolicy) -> io::Result<()> {
    match policy {
        SyncPolicy::None => Ok(()),
        // Rust's std issues F_FULLFSYNC here on Apple targets.
        SyncPolicy::Full => file.sync_data(),
        #[cfg(target_vendor = "apple")]
        SyncPolicy::Os => {
            use std::os::fd::AsRawFd;
            // SAFETY: the descriptor is owned by `file`, which outlives the call.
            if unsafe { libc::fsync(file.as_raw_fd()) } == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
        #[cfg(not(target_vendor = "apple"))]
        SyncPolicy::Os => file.sync_data(),
    }
}

/// Flush the directory entry of `path`, after creating or renaming it.
pub fn sync_parent(path: &Path) -> io::Result<()> {
    match path.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(dir) => File::open(dir)?.sync_all(),
        None => File::open(".")?.sync_all(),
    }
}

fn bounded(name: &str) -> Result<(), LedgerError> {
    if name.len() > MAX_NAME {
        Err(LedgerError::Limit)
    } else {
        Ok(())
    }
}

impl SideEffectLedger {
    /// Open or create the ledger and take its exclusive writer lock. A torn
    /// final batch is trimmed and reported; other damage is an error.
    pub fn open(
        path: impl AsRef<Path>,
        policy: SyncPolicy,
        key: Option<&Hash>,
    ) -> Result<(Self, Recovery), LedgerError> {
        let path = path.as_ref();
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .create(true)
            .open(path)?;
        file.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => LedgerError::Locked,
            std::fs::TryLockError::Error(e) => e.into(),
        })?;
        let mac = key.map(Mac::new);
        let mut total = file.metadata()?.len();
        if total < MAGIC.len() as u64 {
            // Empty, or a creation that crashed before its header was flushed.
            let mut start = Vec::new();
            (&file).read_to_end(&mut start)?;
            if !MAGIC.starts_with(&start) {
                return Err(LedgerError::Unsupported);
            }
            file.set_len(0)?;
            file.write_all(MAGIC)?;
            sync(&file, policy)?;
            sync_parent(path)?;
            total = MAGIC.len() as u64;
        }
        let mut book = Book::default();
        // A separate handle reads from the start; the writer stays in append mode.
        let end = scan(
            File::open(path)?,
            total,
            mac.as_ref(),
            |seq, payload, record| book.apply(seq, payload, &record),
        )?;
        if end.torn > 0 {
            file.set_len(end.good)?;
        }
        // A writer killed between its write and its flush leaves entries in the
        // OS cache that no caller was told were durable. Flush once so every
        // entry reported from here on survives power loss as well.
        sync(&file, policy)?;
        let entries = book.tree.len();
        let recovery = Recovery {
            entries,
            dropped_bytes: end.torn,
            in_doubt: book.in_doubt(),
        };
        Ok((
            Self {
                file,
                policy,
                mac,
                inner: Mutex::new(Inner {
                    book,
                    chain: end.chain,
                    next: entries,
                    durable: entries,
                    durable_chain: end.chain,
                    pending: Vec::new(),
                    spare: Vec::new(),
                    flushing: false,
                    failed: false,
                }),
                flushed: Condvar::new(),
            },
            recovery,
        ))
    }

    fn lock(&self) -> Result<MutexGuard<'_, Inner>, LedgerError> {
        let g = self.inner.lock().map_err(|_| LedgerError::Poisoned)?;
        if g.failed {
            return Err(LedgerError::Poisoned);
        }
        Ok(g)
    }

    fn wait<'a>(&'a self, g: MutexGuard<'a, Inner>) -> Result<MutexGuard<'a, Inner>, LedgerError> {
        let g = self.flushed.wait(g).map_err(|_| LedgerError::Poisoned)?;
        if g.failed {
            return Err(LedgerError::Poisoned);
        }
        Ok(g)
    }

    /// Return once entry `seq` is durable. The first waiter flushes every
    /// pending frame with one write and one sync; the rest wait for it.
    fn wait_durable<'a>(
        &'a self,
        mut g: MutexGuard<'a, Inner>,
        seq: u64,
    ) -> Result<MutexGuard<'a, Inner>, LedgerError> {
        while g.durable <= seq {
            if g.flushing {
                g = self.wait(g)?;
                continue;
            }
            g.flushing = true;
            let spare = std::mem::take(&mut g.spare);
            let mut batch = std::mem::replace(&mut g.pending, spare);
            let (upto, chain) = (g.next, g.chain);
            drop(g);
            let result = (&self.file)
                .write_all(&batch)
                .and_then(|()| sync(&self.file, self.policy));
            g = self.inner.lock().map_err(|_| LedgerError::Poisoned)?;
            g.flushing = false;
            batch.clear();
            g.spare = batch;
            match result {
                Ok(()) => {
                    g.durable = upto;
                    g.durable_chain = chain;
                }
                Err(_) => g.failed = true,
            }
            self.flushed.notify_all();
            if g.failed {
                return Err(LedgerError::Poisoned);
            }
        }
        Ok(g)
    }

    /// Assign the next sequence number and queue the frame for the next flush.
    fn stage<'a>(
        &'a self,
        mut g: MutexGuard<'a, Inner>,
        record: &Record,
    ) -> Result<(MutexGuard<'a, Inner>, u64), LedgerError> {
        let payload = bincode::encode_to_vec(record, standard()).map_err(|_| LedgerError::Limit)?;
        if payload.len() > MAX_PAYLOAD {
            return Err(LedgerError::Limit);
        }
        let size = LEN + payload.len() + HASH;
        while !g.pending.is_empty() && g.pending.len() + size > MAX_BATCH {
            g = self.wait(g)?;
        }
        let seq = g.next;
        g.book.apply(seq, &payload, record)?;
        let chain = link(self.mac.as_ref(), &g.chain, &payload);
        g.chain = chain;
        g.next += 1;
        g.pending
            .extend_from_slice(&(payload.len() as u32).to_le_bytes());
        g.pending.extend_from_slice(&payload);
        g.pending.extend_from_slice(&chain);
        Ok((g, seq))
    }

    fn append<'a>(
        &'a self,
        g: MutexGuard<'a, Inner>,
        record: &Record,
    ) -> Result<(MutexGuard<'a, Inner>, u64), LedgerError> {
        let (g, seq) = self.stage(g, record)?;
        Ok((self.wait_durable(g, seq)?, seq))
    }

    /// Make every queued entry durable.
    pub fn flush(&self) -> Result<(), LedgerError> {
        let g = self.lock()?;
        if g.next > g.durable {
            let last = g.next - 1;
            drop(self.wait_durable(g, last)?);
        }
        Ok(())
    }

    /// Durably record the intent to perform `key` before the provider runs.
    /// A key that is already present is returned unchanged, never repeated.
    pub fn begin(
        &self,
        key: EffectKey,
        tool: &str,
        request: &[u8],
    ) -> Result<Recorded, LedgerError> {
        bounded(&key.agent)?;
        bounded(&key.branch)?;
        bounded(tool)?;
        if u32::try_from(request.len()).is_err() {
            return Err(LedgerError::Limit);
        }
        let g = self.lock()?;
        if let Some(&seq) = g.book.keys.get(&key_id(&key)?) {
            let g = self.wait_durable(g, seq)?;
            return Ok(Recorded::Existing {
                seq,
                state: g.book.state(seq),
            });
        }
        let record = Record::Intent {
            key,
            tool: tool.into(),
            request_hash: Sha256::digest(request).into(),
            unix_nanos: now(),
        };
        self.append(g, &record).map(|(_, seq)| Recorded::New(seq))
    }

    /// Durably close an intent with what the provider reported.
    pub fn finish(&self, intent: u64, status: Status, reply: &[u8]) -> Result<u64, LedgerError> {
        self.close(intent, status, reply, true)
    }

    /// Queue the outcome without waiting for a flush. It becomes durable with
    /// the next append, [`Self::flush`] or drop. A crash before then leaves
    /// the effect in doubt, which is safe: never the reverse. Saves one device
    /// flush per effect.
    pub fn finish_deferred(
        &self,
        intent: u64,
        status: Status,
        reply: &[u8],
    ) -> Result<u64, LedgerError> {
        self.close(intent, status, reply, false)
    }

    fn close(
        &self,
        intent: u64,
        status: Status,
        reply: &[u8],
        wait: bool,
    ) -> Result<u64, LedgerError> {
        let g = self.lock()?;
        if g.book.intents.binary_search(&intent).is_err() {
            return Err(LedgerError::UnknownIntent);
        }
        if g.book.outcomes.contains_key(&intent) {
            return Err(LedgerError::AlreadyResolved);
        }
        let record = Record::Outcome {
            intent,
            status,
            reply_hash: Sha256::digest(reply).into(),
            unix_nanos: now(),
        };
        if wait {
            self.append(g, &record).map(|(_, seq)| seq)
        } else {
            self.stage(g, &record).map(|(_, seq)| seq)
        }
    }

    /// Only durable entries are reported.
    pub fn lookup(&self, key: &EffectKey) -> Result<Option<(u64, EffectState)>, LedgerError> {
        let g = self.lock()?;
        let id = key_id(key)?;
        Ok(g.book
            .keys
            .get(&id)
            .filter(|s| **s < g.durable)
            .map(|&s| (s, g.book.state(s))))
    }

    /// Intents with no outcome: the provider may or may not have acted.
    pub fn in_doubt(&self) -> Result<Vec<u64>, LedgerError> {
        let g = self.lock()?;
        let durable = g.durable;
        Ok(g.book
            .in_doubt()
            .into_iter()
            .filter(|s| *s < durable)
            .collect())
    }

    pub fn head(&self) -> Result<Head, LedgerError> {
        let g = self.lock()?;
        Ok(Head {
            size: g.durable,
            root: g.book.tree.mth(0, g.durable),
            chain: g.durable_chain,
        })
    }

    /// Inclusion proof for entry `index` in the durable tree of `size` entries.
    pub fn prove(&self, index: u64, size: u64) -> Result<Proof, LedgerError> {
        let g = self.lock()?;
        if index >= size || size > g.durable {
            return Err(LedgerError::OutOfRange);
        }
        let mut path = Vec::with_capacity(64);
        g.book.tree.path(index, 0, size, &mut path);
        Ok(Proof {
            index,
            size,
            leaf: g.book.tree.levels[0][index as usize],
            path,
        })
    }
}

impl Drop for SideEffectLedger {
    /// Best effort: write deferred outcomes. Errors leave them in doubt.
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

/// Read-only audit of a ledger file, safe to run on a copy. Reports a torn
/// tail instead of trimming it. Use the same key the writer used.
pub fn verify_file(path: impl AsRef<Path>, key: Option<&Hash>) -> Result<Audit, LedgerError> {
    let file = File::open(path)?;
    let total = file.metadata()?.len();
    let mac = key.map(Mac::new);
    let mut book = Book::default();
    let mut records = Vec::new();
    let end = scan(file, total, mac.as_ref(), |seq, payload, record| {
        book.apply(seq, payload, &record)?;
        records.push(record);
        Ok(())
    })?;
    let size = book.tree.len();
    Ok(Audit {
        records,
        head: Head {
            size,
            root: book.tree.mth(0, size),
            chain: end.chain,
        },
        torn_bytes: end.torn,
    })
}

/// Where an irreversible call came from.
#[derive(Clone, Copy, Debug)]
pub struct Origin<'a> {
    pub agent: &'a str,
    pub branch: &'a str,
    pub turn: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum EffectError {
    /// The provider was not called; the key is already in the ledger.
    AlreadyRecorded { seq: u64, state: EffectState },
    /// The provider was not called and nothing is in doubt.
    BeforeCall(LedgerError),
    /// The tape refused the call before dispatch. The intent was closed as
    /// `NotDispatched` when the ledger allowed it.
    Refused { intent: u64, error: CallbackError },
    /// The provider ran. Never retry. If `recorded` is false the intent is
    /// still in doubt on disk.
    AfterCall {
        intent: u64,
        reply: Reply<Vec<u8>>,
        recorded: bool,
    },
}

impl Recorder {
    /// Run a host call that cannot be rewound. The intent is durable before
    /// the provider runs; the outcome is queued and becomes durable with the
    /// next ledger flush (see [`SideEffectLedger::finish_deferred`]). The DET-11 tape records the call as usual, so a replay after
    /// rewind reads the tape and never reaches the provider or the ledger.
    pub async fn external_effect<F>(
        &self,
        ledger: &SideEffectLedger,
        origin: Origin<'_>,
        task: TaskId,
        name: &str,
        request: &[u8],
        invoke: impl FnOnce() -> F,
    ) -> Result<Reply<Vec<u8>>, EffectError>
    where
        F: Future<Output = Reply<Vec<u8>>>,
    {
        let key = EffectKey::new(origin.agent, origin.branch, origin.turn, name, request);
        let intent = match ledger.begin(key, name, request) {
            Ok(Recorded::New(seq)) => seq,
            Ok(Recorded::Existing { seq, state }) => {
                return Err(EffectError::AlreadyRecorded { seq, state });
            }
            Err(e) => return Err(EffectError::BeforeCall(e)),
        };
        // A dropped future leaves the intent in doubt, which is the truth.
        let (reply, tape) = match self.external_lookup(task, name, request, invoke).await {
            Ok(reply) => (reply, None),
            Err(CallbackError::AfterCall { error, reply }) => (reply, Some(error)),
            Err(error @ CallbackError::BeforeCall(_)) => {
                let _ = ledger.finish(intent, Status::NotDispatched, &[]);
                return Err(EffectError::Refused { intent, error });
            }
        };
        let bytes: &[u8] = match &reply {
            Reply::Value(b) | Reply::Exception(b) => b,
            _ => &[],
        };
        // The intent was synced before dispatch. The outcome rides on the next
        // flush: a crash in between reports this effect as in doubt.
        let recorded = ledger
            .finish_deferred(intent, Status::from(&reply), bytes)
            .is_ok();
        if recorded && tape.is_none() {
            Ok(reply)
        } else {
            Err(EffectError::AfterCall {
                intent,
                reply,
                recorded,
            })
        }
    }
}

#[cfg(test)]
mod tests;
