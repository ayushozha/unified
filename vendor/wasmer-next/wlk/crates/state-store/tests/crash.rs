//! A real process dies while it commits, then the store is reopened here. Every
//! commit it reported must be there.
#![cfg(unix)]
use std::{
    collections::HashMap,
    env,
    io::{Read, Write as _},
    os::unix::process::ExitStatusExt,
    process::{Command, Stdio},
    thread,
    time::Duration,
};
use wlk_state_store::{DurableStore, Key, StateStore, StoreError, SyncPolicy, Write};

const DIR: &str = "WLK_STATE_STORE_CRASH_DIR";
const THREADS: u64 = 4;
const ROUNDS: u64 = 25;
const TTL: Duration = Duration::from_secs(1);
const SIGKILL: i32 = 9;
const SIGXFSZ: i32 = 25;

fn key(thread: u64) -> Key {
    Key::new("world", thread.to_string())
}

/// Large enough that the log is compacted every few commits. The contents follow from the counter.
fn value(thread: u64, n: u64) -> Vec<u8> {
    let mut bytes = vec![(thread * 31 + n) as u8; 200 << 10];
    bytes[..8].copy_from_slice(&n.to_le_bytes());
    bytes
}

fn count(value: &[u8]) -> u64 {
    u64::from_le_bytes(value[..8].try_into().unwrap())
}

/// Runs in the child: commit forever and report each commit after it returns.
#[test]
#[ignore = "started by the other tests in this file"]
fn writer() {
    let Ok(dir) = env::var(DIR) else { return };
    let (store, _) = DurableStore::open(dir, SyncPolicy::Os).unwrap();
    let report = |line: String| std::io::stderr().write_all(line.as_bytes()).unwrap();
    // The lease of the killed process of the round before may still be live.
    let owner = std::process::id().to_string();
    let lease = loop {
        match store.acquire(&Key::new("world", "owned"), &owner, TTL) {
            Ok(lease) => break lease,
            Err(StoreError::Held { remaining, .. }) => thread::sleep(remaining),
            Err(e) => panic!("{e}"),
        }
    };
    report(format!("lease {}\n", lease.token));
    thread::scope(|scope| {
        for t in 0..THREADS {
            let store = &store;
            scope.spawn(move || {
                loop {
                    let old = store.get(&key(t)).unwrap();
                    let n = old.as_ref().map_or(0, |r| count(&r.value)) + 1;
                    let write = Write {
                        key: key(t),
                        expect: old.map(|r| r.version),
                        value: Some(value(t, n).into()),
                    };
                    store.commit(&[write], None).unwrap();
                    report(format!("{t} {n}\n"));
                }
            });
        }
    });
}

/// The highest count each thread reported, and the fencing token.
fn parse(output: &str) -> (HashMap<u64, u64>, u64) {
    let (mut reported, mut token) = (HashMap::new(), 0);
    for line in output.lines() {
        let (what, n) = line.split_once(' ').unwrap();
        let n = n.parse().unwrap();
        match what {
            "lease" => token = n,
            thread => {
                reported.insert(thread.parse().unwrap(), n);
            }
        }
    }
    (reported, token)
}

fn check(store: &DurableStore, reported: &HashMap<u64, u64>) {
    for t in 0..THREADS {
        let record = store.get(&key(t)).unwrap();
        let found = record.as_ref().map_or(0, |r| count(&r.value));
        let reported = reported.get(&t).copied().unwrap_or(0);
        // More than reported is fine: it died before it could report.
        assert!(
            reported <= found,
            "thread {t}: reported {reported}, found {found}"
        );
        if let Some(record) = record {
            assert_eq!(*record.value, value(t, found), "contents are intact");
        }
    }
}

/// The kernel stops the write that crosses the file size limit part way, then
/// kills the process with SIGXFSZ. That leaves half a batch every time, which
/// SIGKILL does not: a kernel may finish the running write first.
#[test]
fn a_writer_that_dies_inside_a_write_loses_nothing_it_reported() {
    const LIMIT: &str = "ulimit -f 3000 && ulimit -c 0 && exec \"$0\" --exact writer --ignored";
    let dir = tempfile::tempdir().unwrap();
    let child = Command::new("sh")
        .args(["-c", LIMIT])
        .arg(env::current_exe().unwrap())
        .env(DIR, dir.path())
        .output()
        .unwrap();
    assert_eq!(child.status.signal(), Some(SIGXFSZ));
    let (reported, _) = parse(&String::from_utf8(child.stderr).unwrap());
    assert!(!reported.is_empty());
    let (store, recovery) = DurableStore::open(dir.path(), SyncPolicy::Os).unwrap();
    assert!(recovery.dropped_bytes > 0, "the write was not cut short");
    check(&store, &reported);
}

#[test]
fn a_killed_writer_loses_nothing_it_reported() {
    let dir = tempfile::tempdir().unwrap();
    let (mut torn, mut commits, mut last_token) = (0, 0, 0);
    for round in 0..ROUNDS {
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "writer", "--ignored"])
            .env(DIR, dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stderr = child.stderr.take().unwrap();
        // Wait for the first report, then kill at a different moment each round.
        let mut output = vec![0; 1];
        stderr.read_exact(&mut output).unwrap();
        thread::sleep(Duration::from_micros(20_000 + round * 1_730));
        child.kill().unwrap();
        assert_eq!(child.wait().unwrap().signal(), Some(SIGKILL));
        stderr.read_to_end(&mut output).unwrap();

        let output = String::from_utf8(output).unwrap();
        let (reported, token) = parse(&output);
        commits += output.lines().count() - 1;
        assert!(token > last_token, "fencing tokens must grow");
        last_token = token;

        let (store, recovery) = DurableStore::open(dir.path(), SyncPolicy::Os).unwrap();
        torn += u64::from(recovery.dropped_bytes > 0);
        check(&store, &reported);
        // The dead owner's lease came back, so nobody can slip in early.
        let owned = Key::new("world", "owned");
        assert!(matches!(
            store.acquire(&owned, "other", TTL),
            Err(StoreError::Held { .. })
        ));
    }
    println!("{ROUNDS} kills, {commits} commits reported, {torn} logs cut mid-write");
    assert!(commits > 0);
}
