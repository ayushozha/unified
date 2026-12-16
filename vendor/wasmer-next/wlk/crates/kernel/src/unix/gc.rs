//! Files in flight in `SCM_RIGHTS` messages and the collection of Unix sockets that only such
//! messages keep alive (`net/unix/garbage.c`).
//!
//! - Each queued message's files are charged to the sender's user (`user->unix_inflight`),
//!   which `too_many_unix_fds` compares with the sender's `RLIMIT_NOFILE`.
//! - The Unix sockets among them are vertices of a graph whose edges are the messages: a
//!   socket in flight in another socket's receive queue (or in the queue of a connection a
//!   listener has not accepted yet) can be reached through that socket.
//! - A socket whose every reference is a message in flight is a candidate. Collection is the
//!   mark and sweep `unix_gc` made until Linux 6.10 replaced it with an SCC walk that finds the
//!   same sockets: candidates referenced from outside the candidates are live, so is everything
//!   their queues hold, and the receive queues of the candidates left are purged, which drops
//!   the last references to them.
//!
//! Collections run when a Unix socket is released while sockets are in flight, when a
//! sender has many files in flight (`unix_schedule_gc`), and when a Unix socket's descriptor
//! closes (`unix::closed_files`), as a cycle's last descriptor releases nothing. One that left
//! in-flight sockets referenced from outside their messages is retried at call ends
//! ([`Inflight::retry`]), standing in for Linux's `gc_work` running after such holders left.
//!
//! The graph is read without holding the registry while socket queues are locked; a
//! collection that saw the in-flight sockets change (a send, a receive, a peek copying files
//! out) is abandoned for the next one rather than acting on a torn view. Nothing makes a
//! socket judged unreachable reachable again: only a receive from a reachable socket hands
//! out a reference.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
    },
};

use super::{Msg, Sock, UnixFile};
use crate::file::OpenFile;
use crate::sync::MutexExt;

/// `UNIX_INFLIGHT_SANE_USER`: a sender with more files in flight than this collects before
/// sending more Unix sockets.
pub(super) const SANE_USER: usize = super::SCM_MAX_FD * 8;
/// How often one collection retries after the graph changed under it.
const ATTEMPTS: usize = 4;

/// The files in flight of a network namespace's Unix sockets.
#[derive(Default)]
pub(crate) struct Inflight {
    state: Mutex<State>,
    /// Collections asked for since the running one began a round; nonzero while one runs. A
    /// release during a collection (its own purges included) asks it for another round.
    requests: AtomicUsize,
    /// A collection is pending for call ends to retry ([`Inflight::retry`]): its sockets in
    /// flight were referenced from outside their messages, or a dropped table's files wait.
    pending: AtomicBool,
    /// Call ends since the last retry, which runs every [`RETRY_EVERY`].
    skip: AtomicU32,
    /// How many collections ran, for tests.
    #[cfg(test)]
    pub(crate) collections: std::sync::atomic::AtomicU64,
}

#[derive(Default)]
struct State {
    /// `user->unix_inflight`, by real uid.
    users: HashMap<u32, usize>,
    /// The Unix sockets in flight (`gc_inflight_list`), by open file, with the number of
    /// messages holding each.
    sockets: HashMap<usize, (Weak<OpenFile>, usize)>,
    /// Bumped whenever the sockets in flight change or a peek copies some out.
    generation: u64,
    /// The in-flight sockets the last collection found referenced from outside their
    /// messages, with their reference counts, when there were any: see [`Inflight::retry`].
    held: Option<Vec<(usize, usize)>>,
    /// Files of descriptor tables dropped under the kernel's locks, dropped at the next call's
    /// end ([`schedule`]).
    deferred: Vec<Arc<OpenFile>>,
}

/// How many call ends pass between two retries while a collection stays pending: a collection
/// that leaves sockets referenced from outside (descriptors, as Chromium's and Wayland's
/// sockets in flight usually have) stays pending, and the retries' scan of the in-flight
/// sockets must not run at every call.
const RETRY_EVERY: u32 = 256;

/// Ask for a collection of `registry` at the next call's end, from a place that must not
/// collect itself (a descriptor table dropped under the kernel's locks), and drop `files` there,
/// outside those locks: a Unix socket's last reference releases it, which collects.
pub(super) fn schedule(registry: &Arc<Inflight>, files: Vec<Arc<OpenFile>>) {
    let mut st = registry.state.lock_or_recover();
    st.deferred.extend(files);
    // No collection saw these references go, so the next retry collects whatever it finds.
    st.held = None;
    registry.skip.store(0, Ordering::Relaxed);
    registry.pending.store(true, Ordering::Release);
}

/// The in-flight sockets referenced from outside their messages, with their reference counts.
fn held(sockets: &HashMap<usize, (Weak<OpenFile>, usize)>) -> Vec<(usize, usize)> {
    let mut held: Vec<(usize, usize)> = sockets
        .iter()
        .map(|(&k, (file, n))| (k, file.strong_count(), *n))
        .filter(|(_, strong, n)| strong > n)
        .map(|(k, strong, _)| (k, strong))
        .collect();
    held.sort_unstable();
    held
}

fn key(file: &Arc<OpenFile>) -> usize {
    Arc::as_ptr(file) as usize
}

fn unix_socket(file: &OpenFile) -> Option<Arc<Sock>> {
    file.downcast::<UnixFile>().map(|unix| unix.0.clone())
}

impl Inflight {
    /// `user->unix_inflight` of `uid`.
    pub(crate) fn user(&self, uid: u32) -> usize {
        self.state
            .lock_or_recover()
            .users
            .get(&uid)
            .copied()
            .unwrap_or(0)
    }

    /// Whether any Unix socket is in flight, so that a release may have left a cycle.
    fn has_sockets(&self) -> bool {
        !self.state.lock_or_recover().sockets.is_empty()
    }

    /// `unix_add_edges`: `files` were queued in a message from `uid`.
    fn add(&self, files: &[Arc<OpenFile>], uid: u32) {
        let mut st = self.state.lock_or_recover();
        *st.users.entry(uid).or_default() += files.len();
        let mut changed = false;
        for file in files.iter().filter(|f| unix_socket(f).is_some()) {
            st.sockets
                .entry(key(file))
                .or_insert_with(|| (Arc::downgrade(file), 0))
                .1 += 1;
            changed = true;
        }
        st.generation += changed as u64;
    }

    /// `unix_del_edges`: the message holding `files` was received or dropped.
    fn remove(&self, files: &[Arc<OpenFile>], uid: u32) {
        if files.is_empty() {
            return;
        }
        let mut st = self.state.lock_or_recover();
        if let Some(n) = st.users.get_mut(&uid) {
            *n -= files.len();
            if *n == 0 {
                st.users.remove(&uid);
            }
        }
        let mut changed = false;
        for file in files.iter().filter(|f| unix_socket(f).is_some()) {
            if let Some(vertex) = st.sockets.get_mut(&key(file)) {
                vertex.1 -= 1;
                if vertex.1 == 0 {
                    st.sockets.remove(&key(file));
                }
                changed = true;
            }
        }
        st.generation += changed as u64;
    }

    /// `unix_peek_fpl`: a peek copied `files` out of a queue, references the graph does not
    /// show.
    pub(super) fn peeked(&self, files: &[Arc<OpenFile>]) {
        if files.iter().any(|f| unix_socket(f).is_some()) {
            self.state.lock_or_recover().generation += 1;
        }
    }

    /// `unix_schedule_gc(NULL)` from a release: collects if anything is in flight.
    pub(super) fn released(self: &Arc<Self>) {
        if self.has_sockets() {
            self.collect();
        }
    }

    /// Whether the outside references of the in-flight sockets differ from what the last
    /// collection saw.
    fn held_changed(&self) -> bool {
        let st = self.state.lock_or_recover();
        st.held.as_ref() != Some(&held(&st.sockets))
    }

    /// `unix_gc`. A collection already running (this may be called from inside one, as the
    /// purged messages release sockets) is asked to go round once more instead: a request
    /// that a collection's last round may have missed is never lost, as Linux's `gc_work`
    /// queued while it runs runs again.
    pub(crate) fn collect(self: &Arc<Self>) {
        if self.requests.fetch_add(1, Ordering::AcqRel) > 0 {
            return;
        }
        #[cfg(test)]
        self.collections.fetch_add(1, Ordering::Relaxed);
        loop {
            let asked = self.requests.load(Ordering::Acquire);
            // Dropped while this collection runs: the releases they cause only ask for a round.
            let hitlist = (0..ATTEMPTS).find_map(|_| self.walk());
            drop(hitlist);
            self.left_pending();
            if self.requests.fetch_sub(asked, Ordering::AcqRel) == asked {
                return;
            }
        }
    }

    /// After a round: what is still referenced from outside is retried when those references
    /// change. Decided under the state lock, so that a [`schedule`] is not overwritten.
    fn left_pending(&self) {
        let mut st = self.state.lock_or_recover();
        let held = held(&st.sockets);
        st.held = (!held.is_empty()).then_some(held);
        let pending = st.held.is_some() || !st.deferred.is_empty();
        if !pending {
            self.pending.store(false, Ordering::Release);
        } else if !self.pending.swap(true, Ordering::AcqRel) {
            // Newly pending: the next call end retries at once.
            self.skip.store(0, Ordering::Relaxed);
        }
    }

    /// At a call's end: retry a pending collection whose sockets' outside references changed.
    ///
    /// A collection that left sockets referenced from outside their messages stays pending,
    /// as such a reference may be a short-lived holder that drops without releasing anything
    /// (another thread's call in progress on the socket, or one cancelled as its task is
    /// killed); Linux's collection runs from a workqueue a little later, which such holders
    /// have usually left. The first call end after a collection retries at once, then one in
    /// [`RETRY_EVERY`]; one atomic load is the whole cost while nothing is pending.
    pub(crate) fn retry(self: &Arc<Self>) {
        if !self.pending.load(Ordering::Acquire)
            || !self
                .skip
                .fetch_add(1, Ordering::Relaxed)
                .is_multiple_of(RETRY_EVERY)
        {
            return;
        }
        let deferred = std::mem::take(&mut self.state.lock_or_recover().deferred);
        // Their last references release Unix sockets, which collects.
        drop(deferred);
        if self.held_changed() {
            self.skip.store(1, Ordering::Relaxed);
            self.collect();
        }
    }

    /// One mark and sweep. Returns the purged messages, or `None` if the in-flight sockets
    /// changed while the graph was read.
    fn walk(&self) -> Option<Vec<Msg>> {
        let (generation, vertices) = {
            let st = self.state.lock_or_recover();
            let vertices: Vec<_> = st
                .sockets
                .iter()
                .map(|(&k, (file, n))| (k, file.clone(), *n))
                .collect();
            (st.generation, vertices)
        };
        // Candidates: every reference to the file is a message in flight.
        let candidates: HashMap<usize, (usize, Arc<OpenFile>, Arc<Sock>)> = vertices
            .into_iter()
            .filter(|(_, file, n)| file.strong_count() == *n)
            .filter_map(|(k, file, n)| {
                let file = file.upgrade()?;
                let sock = unix_socket(&file)?;
                Some((k, (n, file, sock)))
            })
            .collect();
        if candidates.is_empty() {
            return Some(Vec::new());
        }
        // `scan_children` with `dec_inflight`: the edges out of each candidate.
        let edges: HashMap<usize, Vec<usize>> = candidates
            .iter()
            .map(|(&k, (_, _, sock))| (k, sock.inflight_sockets()))
            .collect();
        let mut remaining: HashMap<usize, usize> =
            candidates.iter().map(|(&k, (n, ..))| (k, *n)).collect();
        for target in edges.values().flatten() {
            if let Some(n) = remaining.get_mut(target) {
                *n = n.saturating_sub(1);
            }
        }
        // `inc_inflight_move_tail`: what a candidate referenced from outside reaches is live.
        let mut live: HashSet<usize> = HashSet::new();
        let mut stack: Vec<usize> = remaining
            .iter()
            .filter(|(_, n)| **n > 0)
            .map(|(&k, _)| k)
            .collect();
        while let Some(k) = stack.pop() {
            if !live.insert(k) {
                continue;
            }
            for target in &edges[&k] {
                if candidates.contains_key(target) && !live.contains(target) {
                    stack.push(*target);
                }
            }
        }
        if self.state.lock_or_recover().generation != generation {
            return None;
        }
        let mut hitlist = Vec::new();
        for (k, (_, _, sock)) in &candidates {
            if !live.contains(k) {
                sock.purge(&mut hitlist);
            }
        }
        Some(hitlist)
    }
}

/// The files of one `SCM_RIGHTS` message while it sits in a queue, counted in [`Inflight`]
/// from queueing until received or dropped.
pub(super) struct InFlight {
    pub(super) files: Vec<Arc<OpenFile>>,
    /// The sender's user, charged for them.
    uid: u32,
    registry: Arc<Inflight>,
}

impl InFlight {
    pub(super) fn new(files: Vec<Arc<OpenFile>>, uid: u32, registry: &Arc<Inflight>) -> Self {
        registry.add(&files, uid);
        Self {
            files,
            uid,
            registry: registry.clone(),
        }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Hands the files to the receiver.
    pub(super) fn take(&mut self) -> Vec<Arc<OpenFile>> {
        let files = std::mem::take(&mut self.files);
        self.registry.remove(&files, self.uid);
        files
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        self.registry.remove(&self.files, self.uid);
    }
}
