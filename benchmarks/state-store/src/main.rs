//! CTL-04 benchmark: `DurableStore` against SQLite in WAL mode with the same
//! semantics, and against a bare append and flush.
//!
//! `state-store-bench <store|sqlite|floor|compaction> <full|os|none> <work dir>` prints one
//! JSON object. `run.py` starts one process per system, policy and round.
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::Write as _,
    path::Path,
    sync::{Arc, Barrier},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use wlk_state_store::{DurableStore, Key, StateStore, SyncPolicy, Write};

/// The same flush as the store uses.
fn sync(file: &File, policy: SyncPolicy) {
    match policy {
        SyncPolicy::None => {}
        SyncPolicy::Full => file.sync_data().unwrap(),
        SyncPolicy::Os => {
            use std::os::fd::AsRawFd;
            // SAFETY: `file` is open for the whole call.
            assert_eq!(unsafe { libc::fsync(file.as_raw_fd()) }, 0);
        }
    }
}

const RECORDS: usize = 10_000;
const VALUE: usize = 256;
const THREADS: usize = 8;
const READS: usize = 100_000;
const TTL: Duration = Duration::from_secs(600);

/// Writes per thread. Flushes to the device are slow, so take fewer.
fn writes(policy: SyncPolicy) -> usize {
    match policy {
        SyncPolicy::Full => 300,
        SyncPolicy::Os => 2_000,
        SyncPolicy::None => 20_000,
    }
}

fn name(i: usize) -> String {
    format!("world-{i:08}")
}

/// Visits all records in a scattered but repeatable order.
fn pick(i: usize) -> usize {
    i.wrapping_mul(7919) % RECORDS
}

fn quantiles(mut ns: Vec<u64>) -> String {
    ns.sort_unstable();
    let at = |q: f64| ns[((ns.len() - 1) as f64 * q).round() as usize];
    format!(
        r#"{{"n":{},"p50_ns":{},"p95_ns":{},"p99_ns":{},"max_ns":{},"mean_ns":{}}}"#,
        ns.len(),
        at(0.50),
        at(0.95),
        at(0.99),
        at(1.0),
        ns.iter().sum::<u64>() / ns.len() as u64
    )
}

fn time(n: usize, mut op: impl FnMut(usize)) -> Vec<u64> {
    (0..n)
        .map(|i| {
            let start = Instant::now();
            op(i);
            start.elapsed().as_nanos() as u64
        })
        .collect()
}

/// Run `op` on every thread at once. Returns latencies and operations per second.
fn together(each: usize, op: impl Fn(usize) -> Box<dyn FnMut(usize)> + Sync) -> (Vec<u64>, u64) {
    let barrier = Barrier::new(THREADS + 1);
    thread::scope(|scope| {
        let workers: Vec<_> = (0..THREADS)
            .map(|t| {
                let (op, barrier) = (&op, &barrier);
                scope.spawn(move || {
                    let op = op(t);
                    barrier.wait();
                    time(each, op)
                })
            })
            .collect();
        barrier.wait();
        let start = Instant::now();
        let ns: Vec<u64> = workers
            .into_iter()
            .flat_map(|w| w.join().unwrap())
            .collect();
        let rate = ns.len() as f64 / start.elapsed().as_secs_f64();
        (ns, rate as u64)
    })
}

#[cfg(target_vendor = "apple")]
fn memory() -> (u64, u64) {
    // SAFETY: the kernel fills the zeroed struct that matches the flavor.
    unsafe {
        let mut info: libc::rusage_info_v2 = std::mem::zeroed();
        let info_ptr = (&raw mut info).cast();
        let result = libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V2, info_ptr);
        assert_eq!(result, 0);
        (info.ri_phys_footprint, info.ri_resident_size)
    }
}

#[cfg(not(target_vendor = "apple"))]
fn memory() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let rss = status.lines().find_map(|l| l.strip_prefix("VmRSS:"));
    let kib = rss.unwrap().trim().trim_end_matches(" kB");
    (0, kib.parse::<u64>().unwrap() * 1024)
}

type Out = BTreeMap<&'static str, String>;

fn store(policy: SyncPolicy, dir: &Path, out: &mut Out) {
    let key = |i| Key::new("world", name(i));
    let put = |i, expect| Write {
        key: key(i),
        expect,
        value: Some(vec![i as u8; VALUE].into()),
    };
    let store = DurableStore::open(dir, policy).unwrap().0;
    let mut versions = Vec::new();
    for chunk in (0..RECORDS).collect::<Vec<_>>().chunks(1000) {
        let batch: Vec<_> = chunk.iter().map(|i| put(*i, None)).collect();
        let version = store.commit(&batch, None).unwrap();
        versions.resize(versions.len() + chunk.len(), version);
    }
    let write = |i: usize| {
        let i = pick(i);
        versions[i] = store.commit(&[put(i, Some(versions[i]))], None).unwrap();
    };
    out.insert("write", quantiles(time(writes(policy), write)));
    let keys: Vec<Key> = (0..RECORDS).map(key).collect();
    let read = |i| assert!(store.get(&keys[pick(i)]).unwrap().is_some());
    out.insert("read", quantiles(time(READS, read)));
    let mut leases = Vec::new();
    let acquire = |i| leases.push(store.acquire(&keys[i], "worker-1", TTL).unwrap());
    out.insert("lease_acquire", quantiles(time(300, acquire)));
    let renew = |i| store.renew(&leases[i % 300]).unwrap();
    out.insert("lease_renew", quantiles(time(writes(policy), renew)));

    let store = Arc::new(store);
    let (ns, rate) = together(writes(policy), |t| {
        let store = store.clone();
        let key = Key::new("job", name(t));
        let mut expect = None;
        Box::new(move |i| {
            let value = Some(vec![i as u8; VALUE].into());
            let write = Write {
                key: key.clone(),
                expect,
                value,
            };
            expect = Some(store.commit(&[write], None).unwrap());
        })
    });
    out.insert("write_8_threads", quantiles(ns));
    out.insert("write_8_threads_per_s", rate.to_string());
    drop(store);
    let start = Instant::now();
    let (_store, recovery) = DurableStore::open(dir, policy).unwrap();
    out.insert("reopen_ns", start.elapsed().as_nanos().to_string());
    assert_eq!(recovery.records, RECORDS + THREADS);
}

fn connect(path: &Path, policy: SyncPolicy) -> Connection {
    let db = Connection::open(path).unwrap();
    db.busy_timeout(Duration::from_secs(120)).unwrap();
    let (sync, full) = match policy {
        SyncPolicy::Full => ("FULL", 1),
        SyncPolicy::Os => ("FULL", 0),
        SyncPolicy::None => ("OFF", 0),
    };
    db.execute_batch(&format!(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous={sync};
         PRAGMA fullfsync={full}; PRAGMA checkpoint_fullfsync={full};
         CREATE TABLE IF NOT EXISTS records(kind TEXT, name TEXT, version INTEGER NOT NULL,
           value BLOB NOT NULL, PRIMARY KEY(kind, name)) WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS leases(kind TEXT, name TEXT, owner TEXT NOT NULL,
           token INTEGER NOT NULL, expires INTEGER NOT NULL, PRIMARY KEY(kind, name)) WITHOUT ROWID;"
    ))
    .unwrap();
    db
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

const UPDATE: &str =
    "UPDATE records SET value=?1, version=version+1 WHERE kind=?2 AND name=?3 AND version=?4";
const INSERT: &str = "INSERT INTO records VALUES(?1, ?2, 1, ?3)";

fn sqlite(policy: SyncPolicy, dir: &Path, out: &mut Out) {
    let path = dir.join("bench.db");
    let mut db = connect(&path, policy);
    let load = db.transaction().unwrap();
    for i in 0..RECORDS {
        load.execute(INSERT, params!["world", name(i), vec![i as u8; VALUE]])
            .unwrap();
    }
    load.commit().unwrap();
    let mut versions = vec![1i64; RECORDS];
    let write = |i: usize| {
        let i = pick(i);
        let row = params![vec![i as u8; VALUE], "world", name(i), versions[i]];
        assert_eq!(db.prepare_cached(UPDATE).unwrap().execute(row).unwrap(), 1);
        versions[i] += 1;
    };
    out.insert("write", quantiles(time(writes(policy), write)));
    let names: Vec<String> = (0..RECORDS).map(name).collect();
    let mut get = db
        .prepare("SELECT version, value FROM records WHERE kind=?1 AND name=?2")
        .unwrap();
    let read = |i| {
        let row = get.query_row(params!["world", names[pick(i)]], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        });
        assert!(row.optional().unwrap().is_some());
    };
    out.insert("read", quantiles(time(READS, read)));
    let mut take = db
        .prepare(
            "INSERT INTO leases VALUES('world', ?1, 'worker-1', 1, ?2) ON CONFLICT DO UPDATE
             SET owner=excluded.owner, token=token+1, expires=excluded.expires WHERE expires<?3",
        )
        .unwrap();
    let ttl = TTL.as_millis() as i64;
    let acquire = |i: usize| {
        let row = params![names[i], now_ms() + ttl, now_ms()];
        assert_eq!(take.execute(row).unwrap(), 1);
    };
    out.insert("lease_acquire", quantiles(time(300, acquire)));
    let mut extend = db
        .prepare("UPDATE leases SET expires=?1 WHERE kind='world' AND name=?2 AND token=1 AND expires>?3")
        .unwrap();
    let renew = |i: usize| {
        let row = params![now_ms() + ttl, names[i % 300], now_ms()];
        assert_eq!(extend.execute(row).unwrap(), 1);
    };
    out.insert("lease_renew", quantiles(time(writes(policy), renew)));

    let (ns, rate) = together(writes(policy), |t| {
        let (db, name) = (connect(&path, policy), name(t));
        db.execute(INSERT, params!["job", name, vec![0u8; VALUE]])
            .unwrap();
        let mut version = 1i64;
        Box::new(move |i| {
            let row = params![vec![i as u8; VALUE], "job", name, version];
            assert_eq!(db.prepare_cached(UPDATE).unwrap().execute(row).unwrap(), 1);
            version += 1;
        })
    });
    out.insert("write_8_threads", quantiles(ns));
    out.insert("write_8_threads_per_s", rate.to_string());
    drop((get, take, extend));
    drop(db);
    let start = Instant::now();
    let db = connect(&path, policy);
    let n: u32 = db
        .query_row("SELECT count(*) FROM records", [], |r| r.get(0))
        .unwrap();
    out.insert("reopen_ns", start.elapsed().as_nanos().to_string());
    assert_eq!(n as usize, RECORDS + THREADS);
    let version = rusqlite::version();
    out.insert("sqlite_version", format!("\"{version}\""));
}

/// The least any log can do: append one record's bytes and flush.
fn floor(policy: SyncPolicy, dir: &Path, out: &mut Out) {
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("floor.log"))
        .unwrap();
    let write = |i| {
        file.write_all(&[i as u8; VALUE]).unwrap();
        sync(&file, policy);
    };
    out.insert("write", quantiles(time(writes(policy), write)));
}

/// How long a commit waits when it has to compact 100,000 records.
fn compaction(policy: SyncPolicy, dir: &Path, out: &mut Out) {
    let store = DurableStore::open(dir, policy).unwrap().0;
    let ids: Vec<usize> = (0..100_000).collect();
    let mut versions = vec![None; ids.len()];
    let mut ns = Vec::new();
    // Rewrite everything until the log has been compacted several times.
    for _ in 0..6 {
        for chunk in ids.chunks(1000) {
            let write = |i: &usize| Write {
                key: Key::new("world", name(*i)),
                expect: versions[*i],
                value: Some(vec![*i as u8; VALUE].into()),
            };
            let batch: Vec<_> = chunk.iter().map(write).collect();
            let start = Instant::now();
            let version = store.commit(&batch, None).unwrap();
            ns.push(start.elapsed().as_nanos() as u64);
            versions[chunk[0]..chunk[0] + chunk.len()].fill(Some(version));
        }
    }
    out.insert("commit_of_1000_records", quantiles(ns));
    let log = std::fs::metadata(dir.join("state.log")).unwrap().len();
    out.insert("log_bytes", log.to_string());
    drop(store);
    let start = Instant::now();
    let _store = DurableStore::open(dir, policy).unwrap();
    out.insert("reopen_ns", start.elapsed().as_nanos().to_string());
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, system, policy, dir] = &args[..] else {
        panic!(
            "usage: state-store-bench <store|sqlite|floor|compaction> <full|os|none> <work dir>"
        );
    };
    let policy = match policy.as_str() {
        "full" => SyncPolicy::Full,
        "os" => SyncPolicy::Os,
        "none" => SyncPolicy::None,
        other => panic!("unknown policy {other}"),
    };
    let (mut out, before) = (Out::new(), memory());
    match system.as_str() {
        "store" => store(policy, Path::new(dir), &mut out),
        "sqlite" => sqlite(policy, Path::new(dir), &mut out),
        "compaction" => compaction(policy, Path::new(dir), &mut out),
        "floor" => floor(policy, Path::new(dir), &mut out),
        other => panic!("unknown system {other}"),
    }
    let after = memory();
    out.insert("phys_footprint_bytes", after.0.to_string());
    out.insert(
        "phys_footprint_growth_bytes",
        after.0.saturating_sub(before.0).to_string(),
    );
    out.insert("rss_bytes", after.1.to_string());
    let fields: Vec<String> = out.iter().map(|(k, v)| format!("\"{k}\":{v}")).collect();
    println!("{{{}}}", fields.join(","));
}
