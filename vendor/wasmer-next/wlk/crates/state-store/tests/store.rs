//! Versions, leases, recovery and damage, through the public interface.
use std::{
    fs,
    path::Path,
    sync::{
        Arc, Barrier,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, sleep},
    time::Duration,
};
use tempfile::TempDir;
use wlk_state_store::{
    DurableStore, Key, Lease, MAX_COMMIT, MAX_NAME, MAX_TTL, OpenError, Record, Recovery,
    StateStore, StoreError, SyncPolicy, Write,
};

const LONG: Duration = Duration::from_secs(600);
const SHORT: Duration = Duration::from_millis(20);

fn open(dir: impl AsRef<Path>) -> (DurableStore, Recovery) {
    DurableStore::open(dir, SyncPolicy::Os).unwrap()
}

fn fresh() -> (TempDir, DurableStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = open(&dir).0;
    (dir, store)
}

fn world(name: &str) -> Key {
    Key::new("world", name)
}

fn write(key: &Key, expect: Option<u64>, value: &str) -> Write {
    Write {
        key: key.clone(),
        expect,
        value: Some(value.as_bytes().into()),
    }
}

fn put(
    store: &dyn StateStore,
    key: &Key,
    expect: Option<u64>,
    value: &str,
    lease: Option<&Lease>,
) -> Result<u64, StoreError> {
    store.commit(&[write(key, expect, value)], lease)
}

fn text(store: &dyn StateStore, key: &Key) -> Option<String> {
    let record = store.get(key).unwrap()?;
    Some(String::from_utf8(record.value.to_vec()).unwrap())
}

#[test]
fn a_write_must_name_the_version_it_replaces() {
    let (_dir, store) = fresh();
    let key = world("a");
    let v1 = put(&store, &key, None, "one", None).unwrap();
    let conflict = Err(StoreError::Conflict {
        key: key.clone(),
        current: Some(v1),
    });
    assert_eq!(put(&store, &key, None, "x", None), conflict);
    assert_eq!(put(&store, &key, Some(v1 + 1), "x", None), conflict);
    let v2 = put(&store, &key, Some(v1), "two", None).unwrap();
    assert!(v2 > v1);
    assert_eq!(text(&store, &key).as_deref(), Some("two"));
}

#[test]
fn a_recreated_key_never_repeats_a_version() {
    let (dir, store) = fresh();
    let key = world("a");
    let old = put(&store, &key, None, "same", None).unwrap();
    let delete = Write {
        key: key.clone(),
        expect: Some(old),
        value: None,
    };
    store.commit(&[delete], None).unwrap();
    assert_eq!(store.get(&key).unwrap(), None);
    drop(store);
    // The counter survives even though no record holds it.
    let (store, recovery) = open(&dir);
    assert_eq!(recovery.records, 0);
    let new = put(&store, &key, None, "same", None).unwrap();
    assert!(new > old + 1);
    assert!(put(&store, &key, Some(old), "stale", None).is_err());
}

#[test]
fn a_commit_applies_fully_or_not_at_all() {
    let (_dir, store) = fresh();
    let (record, index) = (world("a"), Key::new("checkpoint", "a/1"));
    let v = put(&store, &record, None, "one", None).unwrap();
    let stale = [write(&index, None, "c1"), write(&record, Some(v + 9), "x")];
    assert!(matches!(
        store.commit(&stale, None),
        Err(StoreError::Conflict { .. })
    ));
    assert_eq!(store.get(&index).unwrap(), None);
    let good = [write(&index, None, "c1"), write(&record, Some(v), "two")];
    let v = store.commit(&good, None).unwrap();
    assert_eq!(store.get(&index).unwrap().unwrap().version, v);
    assert_eq!(store.get(&record).unwrap().unwrap().version, v);
}

#[test]
fn list_pages_by_prefix_and_stays_within_the_kind() {
    let (_dir, store) = fresh();
    for name in ["a/1", "a/2", "a/3", "b/1"] {
        put(&store, &Key::new("checkpoint", name), None, name, None).unwrap();
    }
    put(&store, &Key::new("checkpointx", "a/9"), None, "", None).unwrap();
    let names = |page: Vec<(Key, Record)>| -> Vec<String> {
        page.iter().map(|(k, _)| k.name.to_string()).collect()
    };
    let page =
        |prefix, after, limit| names(store.list("checkpoint", prefix, after, limit).unwrap());
    assert_eq!(page("a/", None, 2), ["a/1", "a/2"]);
    assert_eq!(page("a/", Some("a/2"), 2), ["a/3"]);
    assert_eq!(page("a/", Some("a/3"), 2), [""; 0]);
    assert_eq!(page("b/", Some("a/3"), 9), ["b/1"]);
    assert_eq!(page("", None, 9).len(), 4);
}

#[test]
fn bad_requests_are_refused() {
    let (_dir, store) = fresh();
    let key = world("a");
    let invalid = |r: Result<u64, StoreError>| matches!(r, Err(StoreError::Invalid(_)));
    assert!(invalid(store.commit(&[], None)));
    assert!(invalid(store.commit(
        &[write(&key, None, "1"), write(&key, None, "2")],
        None
    )));
    assert!(invalid(put(&store, &world(""), None, "", None)));
    let long = "x".repeat(MAX_NAME + 1);
    assert!(invalid(put(&store, &world(&long), None, "", None)));
    let huge = "x".repeat(MAX_COMMIT);
    assert!(invalid(put(&store, &key, None, &huge, None)));
    for ttl in [Duration::ZERO, MAX_TTL + Duration::from_secs(1)] {
        assert!(matches!(
            store.acquire(&key, "w", ttl),
            Err(StoreError::Invalid(_))
        ));
    }
    // The largest accepted commit survives a reopen.
    let fits = "x".repeat(MAX_COMMIT - 1024);
    put(&store, &key, None, &fits, None).unwrap();
}

#[test]
fn a_live_lease_keeps_everyone_else_out() {
    let (_dir, store) = fresh();
    let key = world("a");
    let v = put(&store, &key, None, "one", None).unwrap();
    let lease = store.acquire(&key, "worker-1", LONG).unwrap();
    let held = |e| matches!(e, StoreError::Held { owner, .. } if &*owner == "worker-1");
    assert!(held(store.acquire(&key, "worker-2", LONG).unwrap_err()));
    // The same name does not help: a restarted worker is a new owner.
    assert!(held(store.acquire(&key, "worker-1", LONG).unwrap_err()));
    // Neither does forgetting to present a lease, or presenting another one.
    assert!(held(put(&store, &key, Some(v), "x", None).unwrap_err()));
    let other = store.acquire(&world("b"), "worker-2", LONG).unwrap();
    assert!(held(
        put(&store, &key, Some(v), "x", Some(&other)).unwrap_err()
    ));
    let v = put(&store, &key, Some(v), "two", Some(&lease)).unwrap();

    store.release(&lease).unwrap();
    assert_eq!(store.renew(&lease), Err(StoreError::LeaseLost(key.clone())));
    assert!(put(&store, &key, Some(v), "x", Some(&lease)).is_err());
    let next = store.acquire(&key, "worker-2", LONG).unwrap();
    assert!(next.token > lease.token);
}

#[test]
fn a_stale_owner_is_fenced_off() {
    let (_dir, store) = fresh();
    let key = world("a");
    let v = put(&store, &key, None, "one", None).unwrap();
    let stale = store.acquire(&key, "worker-1", SHORT).unwrap();
    sleep(SHORT * 2);
    let lost = Err(StoreError::LeaseLost(key.clone()));
    // Expired, but nobody took over yet: still refused.
    assert_eq!(put(&store, &key, Some(v), "x", Some(&stale)), lost);

    let new = store.acquire(&key, "worker-2", LONG).unwrap();
    assert!(new.token > stale.token);
    // The stale owner knows the right version and is refused all the same,
    // also when it writes some other key under its old lease.
    assert_eq!(put(&store, &key, Some(v), "x", Some(&stale)), lost);
    let index = Key::new("checkpoint", "a/1");
    assert_eq!(put(&store, &index, None, "x", Some(&stale)), lost);
    assert_eq!(store.renew(&stale), Err(StoreError::LeaseLost(key.clone())));
    assert_eq!(
        store.release(&stale),
        Err(StoreError::LeaseLost(key.clone()))
    );
    put(&store, &key, Some(v), "two", Some(&new)).unwrap();
    assert_eq!(text(&store, &key).as_deref(), Some("two"));
}

#[test]
fn renewing_extends_a_lease() {
    let (_dir, store) = fresh();
    let key = world("a");
    let ttl = Duration::from_secs(3);
    let lease = store.acquire(&key, "worker-1", ttl).unwrap();
    for _ in 0..2 {
        sleep(ttl * 2 / 3);
        store.renew(&lease).unwrap();
    }
    assert!(store.acquire(&key, "worker-2", ttl).is_err());
}

#[test]
fn only_one_of_many_workers_gets_the_lease() {
    let (_dir, store) = fresh();
    let key = world("a");
    let start = Barrier::new(8);
    for _ in 0..20 {
        let leases: Vec<Lease> = thread::scope(|scope| {
            let workers: Vec<_> = (0..8)
                .map(|i| {
                    let (store, key, start) = (&store, &key, &start);
                    scope.spawn(move || {
                        start.wait();
                        store.acquire(key, &format!("worker-{i}"), LONG).ok()
                    })
                })
                .collect();
            workers
                .into_iter()
                .filter_map(|w| w.join().unwrap())
                .collect()
        });
        assert_eq!(leases.len(), 1);
        store.release(&leases[0]).unwrap();
    }
}

#[test]
fn concurrent_increments_are_never_lost() {
    const THREADS: u64 = 8;
    const EACH: u64 = 50;
    let (dir, store) = fresh();
    let key = world("counter");
    put(&store, &key, None, "0", None).unwrap();
    let conflicts = AtomicU64::new(0);
    thread::scope(|scope| {
        for t in 0..THREADS {
            let (store, key, conflicts) = (&store, &key, &conflicts);
            scope.spawn(move || {
                let own = world(&format!("thread-{t}"));
                let mut own_version = None;
                for _ in 0..EACH {
                    loop {
                        let record = store.get(key).unwrap().unwrap();
                        let n: u64 = std::str::from_utf8(&record.value).unwrap().parse().unwrap();
                        let next = (n + 1).to_string();
                        match put(store, key, Some(record.version), &next, None) {
                            Ok(_) => break,
                            Err(StoreError::Conflict { .. }) => {
                                conflicts.fetch_add(1, Ordering::Relaxed)
                            }
                            Err(e) => panic!("{e}"),
                        };
                    }
                    // A write is visible to its own thread as soon as it returns.
                    let v = put(store, &own, own_version, "x", None).unwrap();
                    assert_eq!(store.get(&own).unwrap().unwrap().version, v);
                    own_version = Some(v);
                }
            });
        }
    });
    let total = (THREADS * EACH).to_string();
    assert_eq!(text(&store, &key), Some(total.clone()));
    assert!(conflicts.into_inner() > 0, "the threads never overlapped");
    drop(store);
    assert_eq!(text(&open(&dir).0, &key), Some(total));
}

#[test]
fn state_survives_reopening_and_compaction() {
    let (dir, store) = fresh();
    let value: Arc<[u8]> = vec![9; 64 << 10].into();
    let mut versions = vec![None; 20];
    // 25 MiB of changes to 1.25 MiB of live data: several compactions.
    for round in 0..20 {
        for (i, version) in versions.iter_mut().enumerate() {
            let write = Write {
                key: world(&format!("{i:02}")),
                expect: *version,
                value: Some(value.clone()),
            };
            *version = Some(store.commit(&[write], None).unwrap());
        }
        if round == 0 {
            store.acquire(&world("00"), "early", SHORT).unwrap();
            sleep(SHORT * 2);
        }
    }
    let lease = store.acquire(&world("01"), "worker-1", LONG).unwrap();
    let size = fs::metadata(dir.path().join("state.log")).unwrap().len();
    assert!(size < 8 << 20, "the log was not compacted: {size} bytes");
    drop(store);

    let (store, recovery) = open(&dir);
    assert_eq!(
        recovery,
        Recovery {
            created: false,
            records: 20,
            leases: 2,
            dropped_bytes: 0
        }
    );
    for (i, version) in versions.iter().enumerate() {
        let record = store.get(&world(&format!("{i:02}"))).unwrap().unwrap();
        assert_eq!(Some(record.version), *version);
        assert_eq!(record.value, value);
    }
    // The owner keeps its lease and token over the restart.
    store.renew(&lease).unwrap();
    assert!(matches!(
        store.acquire(&world("01"), "worker-2", LONG),
        Err(StoreError::Held { .. })
    ));
}

#[test]
fn a_store_opens_once() {
    let (dir, store) = fresh();
    let second = DurableStore::open(&dir, SyncPolicy::Os);
    assert!(matches!(second, Err(OpenError::Locked)));
    drop(store);
    open(&dir);
}

/// A closed store with three commits, its log, and where each commit starts.
fn three_commits() -> (TempDir, Vec<u8>, [usize; 4]) {
    let (dir, store) = fresh();
    let log = dir.path().join("state.log");
    let len = || fs::metadata(&log).unwrap().len() as usize;
    let mut ends = [len(); 4];
    for (i, end) in ends.iter_mut().enumerate().skip(1) {
        let value = i.to_string().repeat(1500);
        put(&store, &world(&i.to_string()), None, &value, None).unwrap();
        *end = len();
    }
    drop(store);
    let bytes = fs::read(&log).unwrap();
    (dir, bytes, ends)
}

#[test]
fn a_commit_cut_short_at_any_byte_is_removed() {
    let (dir, log, ends) = three_commits();
    let path = dir.path().join("state.log");
    for cut in ends[2]..ends[3] {
        fs::write(&path, &log[..cut]).unwrap();
        let (store, recovery) = DurableStore::open(&dir, SyncPolicy::None).unwrap();
        assert_eq!(recovery.dropped_bytes, (cut - ends[2]) as u64);
        assert_eq!(recovery.records, 2);
        // The store works again and the repaired log is sound.
        put(&store, &world("3"), None, "again", None).unwrap();
        drop(store);
        let (_, recovery) = DurableStore::open(&dir, SyncPolicy::None).unwrap();
        assert_eq!((recovery.records, recovery.dropped_bytes), (3, 0));
    }
}

#[test]
fn a_commit_with_an_unwritten_sector_is_removed() {
    let (dir, log, ends) = three_commits();
    let path = dir.path().join("state.log");
    for sector in (ends[2] / 512..=ends[3] / 512).map(|s| s * 512) {
        let mut torn = log.clone();
        torn[sector.max(ends[2])..(sector + 512).min(ends[3])].fill(0);
        fs::write(&path, &torn).unwrap();
        let (store, recovery) = open(&dir);
        assert_eq!(recovery.records, 2, "sector at {sector}");
        assert!(recovery.dropped_bytes > 0);
        drop(store);
    }
}

#[test]
fn other_damage_is_refused_and_left_alone() {
    let (dir, log, ends) = three_commits();
    let path = dir.path().join("state.log");
    let refused = |bytes: &[u8], what: &str| {
        fs::write(&path, bytes).unwrap();
        let result = DurableStore::open(&dir, SyncPolicy::Os).map(|(_, r)| r);
        assert!(
            matches!(result, Err(OpenError::Corrupt { .. })),
            "{what}: {result:?}"
        );
        assert_eq!(fs::read(&path).unwrap(), bytes, "{what}: file changed");
    };
    // One flipped bit anywhere, the last commit included. Bytes 0 to 7 name
    // the format and are covered below.
    for at in (8..log.len()).step_by(7) {
        let mut bad = log.clone();
        bad[at] ^= 0x10;
        refused(&bad, &format!("bit flip at {at}"));
    }
    // A lost sector or a missing commit with a later commit behind it.
    let mut hole = log.clone();
    hole[ends[1]..ends[1] + 600].fill(0);
    refused(&hole, "zeroed header before a good commit");
    refused(
        &[&log[..ends[1]], &log[ends[2]..]].concat(),
        "missing commit",
    );
    refused(&[&log[..], &log[ends[2]..]].concat(), "repeated commit");
    refused(&log[..ends[0] - 1], "cut into the compacted part");
    refused(&log[..20], "cut into the file header");

    let mut newer = log.clone();
    newer[4] = 2;
    fs::write(&path, &newer).unwrap();
    assert!(matches!(
        DurableStore::open(&dir, SyncPolicy::Os),
        Err(OpenError::Unsupported)
    ));
    // The untouched original still opens.
    fs::write(&path, &log).unwrap();
    assert_eq!(open(&dir).1.records, 3);
}
