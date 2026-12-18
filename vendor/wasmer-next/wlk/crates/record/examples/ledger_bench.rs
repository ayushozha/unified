//! AGT-17 measurements, driven by `benchmarks/agt17/side_effect_ledger.py`.
//! Every mode prints one JSON line. Usage:
//!   latency <file> <full|os|none> <n>
//!   throughput <file> <full|os|none> <threads> <total>
//!   build <file> <n>          (no sync; for audit, proof and recovery)
//!   verify <file> <reps>
//!   prove <file> <reps>
//!   writer <file> <full|os|none>   (prints each acknowledged sequence number)
//!   effect <file> <full|os|none> <n> <sync|deferred>   (intent plus outcome)
//!   recover <file>
//!   overhead <file> <full|os|none> <n>   (DET-11 host call with and without the ledger)
//!   memory <file>   (footprint of an open ledger)
use futures::executor::block_on;
use std::{
    io::Write,
    sync::{Arc, Barrier},
    time::Instant,
};
use wlk_record::{
    Limits, Recorder, Reply,
    ledger::{
        EffectKey, Origin, Recorded, SideEffectLedger, Status, SyncPolicy, verify_file,
        verify_inclusion,
    },
};
use wlk_syscalls::TaskId;

const KEY: [u8; 32] = [0x5a; 32];

fn policy(name: &str) -> SyncPolicy {
    match name {
        "full" => SyncPolicy::Full,
        "os" => SyncPolicy::Os,
        "none" => SyncPolicy::None,
        other => panic!("unknown policy {other}"),
    }
}

/// The same record every system writes: who, which branch and turn, which
/// tool, and the request digest.
fn effect(ledger: &SideEffectLedger, branch: &str, turn: u64) -> u64 {
    let request = format!("{{\"to\":\"user{turn}@example.test\",\"template\":\"receipt\"}}");
    let key = EffectKey::new("agent-0007", branch, turn, "send_email", request.as_bytes());
    match ledger.begin(key, "send_email", request.as_bytes()) {
        Ok(Recorded::New(seq)) => seq,
        other => panic!("append failed: {other:?}"),
    }
}

fn summary(mut ns: Vec<u128>) -> String {
    ns.sort_unstable();
    let pick = |q: f64| ns[((ns.len() - 1) as f64 * q).round() as usize];
    let mean = ns.iter().sum::<u128>() as f64 / ns.len() as f64;
    format!(
        r#"{{"n":{},"p50_ns":{},"p95_ns":{},"p99_ns":{},"max_ns":{},"mean_ns":{mean:.0}}}"#,
        ns.len(),
        pick(0.50),
        pick(0.95),
        pick(0.99),
        ns[ns.len() - 1]
    )
}

/// Darwin physical footprint and resident size, in bytes.
#[cfg(target_vendor = "apple")]
fn memory() -> (u64, u64) {
    // SAFETY: rusage_info_v2 is plain integers, for which all-zero bytes are valid.
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a writable rusage_info_v2 that lives for the call.
    let rc = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as i32,
            libc::RUSAGE_INFO_V2,
            (&mut info as *mut libc::rusage_info_v2).cast(),
        )
    };
    assert_eq!(rc, 0);
    (info.ri_phys_footprint, info.ri_resident_size)
}

#[cfg(not(target_vendor = "apple"))]
fn memory() -> (u64, u64) {
    (0, 0)
}

fn open(path: &str, sync: SyncPolicy) -> SideEffectLedger {
    SideEffectLedger::open(path, sync, Some(&KEY))
        .expect("open")
        .0
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize| args[i].as_str();
    let num = |i: usize| args[i].parse::<u64>().expect("number");
    match arg(0) {
        "latency" => {
            let ledger = open(arg(1), policy(arg(2)));
            let ns: Vec<u128> = (0..num(3))
                .map(|turn| {
                    let t = Instant::now();
                    effect(&ledger, "main", turn);
                    t.elapsed().as_nanos()
                })
                .collect();
            let bytes = std::fs::metadata(arg(1)).expect("size").len();
            println!(r#"{{"latency":{},"file_bytes":{bytes}}}"#, summary(ns));
        }
        "throughput" => {
            let ledger = Arc::new(open(arg(1), policy(arg(2))));
            let (threads, total) = (num(3), num(4));
            let barrier = Arc::new(Barrier::new(threads as usize + 1));
            let workers: Vec<_> = (0..threads)
                .map(|t| {
                    let (ledger, barrier) = (ledger.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        let branch = format!("fork-{t}");
                        barrier.wait();
                        (0..total / threads)
                            .map(|turn| {
                                let s = Instant::now();
                                effect(&ledger, &branch, turn);
                                s.elapsed().as_nanos()
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            barrier.wait();
            let start = Instant::now();
            let ns: Vec<u128> = workers
                .into_iter()
                .flat_map(|w| w.join().expect("worker"))
                .collect();
            let secs = start.elapsed().as_secs_f64();
            println!(
                r#"{{"threads":{threads},"appends":{},"seconds":{secs:.6},"appends_per_s":{:.1},"latency":{}}}"#,
                ns.len(),
                ns.len() as f64 / secs,
                summary(ns)
            );
        }
        "build" => {
            let ledger = open(arg(1), SyncPolicy::None);
            for turn in 0..num(2) {
                effect(&ledger, "main", turn);
            }
            let bytes = std::fs::metadata(arg(1)).expect("size").len();
            let entries = ledger.head().expect("head").size;
            println!(r#"{{"entries":{entries},"file_bytes":{bytes}}}"#);
        }
        "verify" => {
            let ns: Vec<u128> = (0..num(2))
                .map(|_| {
                    let t = Instant::now();
                    let audit = verify_file(arg(1), Some(&KEY)).expect("audit");
                    assert_eq!(audit.torn_bytes, 0);
                    t.elapsed().as_nanos()
                })
                .collect();
            let entries = verify_file(arg(1), Some(&KEY)).expect("audit").head.size;
            println!(r#"{{"entries":{entries},"verify":{}}}"#, summary(ns));
        }
        "prove" => {
            let t = Instant::now();
            let ledger = open(arg(1), SyncPolicy::None);
            let open_ns = t.elapsed().as_nanos();
            let head = ledger.head().expect("head");
            let (mut prove, mut check) = (Vec::new(), Vec::new());
            let mut bytes = 0;
            for i in 0..num(2) {
                let index = (i * 7_919) % head.size;
                let t = Instant::now();
                let proof = ledger.prove(index, head.size).expect("prove");
                prove.push(t.elapsed().as_nanos());
                let t = Instant::now();
                assert!(verify_inclusion(&proof, &head.root));
                check.push(t.elapsed().as_nanos());
                // index + size + leaf + path, as sent to an auditor.
                bytes = bytes.max(16 + 32 + 32 * proof.path.len());
            }
            println!(
                r#"{{"entries":{},"open_ns":{open_ns},"proof_bytes_max":{bytes},"prove":{},"verify_proof":{}}}"#,
                head.size,
                summary(prove),
                summary(check)
            );
        }
        "writer" => {
            let ledger = open(arg(1), policy(arg(2)));
            let mut out = std::io::stdout().lock();
            for turn in 0.. {
                let seq = effect(&ledger, "crash", turn);
                writeln!(out, "{seq}").expect("stdout");
                out.flush().expect("flush");
            }
        }
        "effect" => {
            // A complete two-phase effect: synced intent, then an outcome that is
            // either synced ("sync") or carried by the next flush ("deferred",
            // as Recorder::external_effect does).
            let ledger = open(arg(1), policy(arg(2)));
            let deferred = arg(4) == "deferred";
            let ns: Vec<u128> = (0..num(3))
                .map(|turn| {
                    let t = Instant::now();
                    let seq = effect(&ledger, "main", turn);
                    if deferred {
                        ledger.finish_deferred(seq, Status::Value, b"250 OK")
                    } else {
                        ledger.finish(seq, Status::Value, b"250 OK")
                    }
                    .expect("finish");
                    t.elapsed().as_nanos()
                })
                .collect();
            println!(r#"{{"effect":{}}}"#, summary(ns));
        }
        "overhead" => {
            let limits = Limits {
                bytes: 1 << 30,
                events: u32::MAX,
            };
            let n = num(3);
            let request = br#"{"to":"user@example.test","template":"receipt"}"#;
            let reply = || async { Reply::Value(b"250 OK".to_vec()) };
            let tape = Recorder::new(limits).expect("tape");
            let base: Vec<u128> = (0..n)
                .map(|_| {
                    let t = Instant::now();
                    block_on(tape.external_lookup(TaskId(1), "send_email", request, reply))
                        .expect("call");
                    t.elapsed().as_nanos()
                })
                .collect();
            let ledger = open(arg(1), policy(arg(2)));
            let tape = Recorder::new(limits).expect("tape");
            let with: Vec<u128> = (0..n)
                .map(|turn| {
                    let origin = Origin {
                        agent: "agent-0007",
                        branch: "main",
                        turn,
                    };
                    let t = Instant::now();
                    block_on(tape.external_effect(
                        &ledger,
                        origin,
                        TaskId(1),
                        "send_email",
                        request,
                        reply,
                    ))
                    .expect("effect");
                    t.elapsed().as_nanos()
                })
                .collect();
            println!(
                r#"{{"baseline_external_lookup":{},"candidate_external_effect":{}}}"#,
                summary(base),
                summary(with)
            );
        }
        "memory" => {
            let before = memory();
            let t = Instant::now();
            let ledger = open(arg(1), SyncPolicy::None);
            let open_ns = t.elapsed().as_nanos();
            let after = memory();
            let entries = ledger.head().expect("head").size;
            println!(
                r#"{{"entries":{entries},"open_ns":{open_ns},"phys_footprint_before":{},"phys_footprint_after":{},"rss_before":{},"rss_after":{},"footprint_bytes_per_entry":{:.1},"rss_bytes_per_entry":{:.1}}}"#,
                before.0,
                after.0,
                before.1,
                after.1,
                (after.0 - before.0) as f64 / entries as f64,
                (after.1 - before.1) as f64 / entries as f64
            );
        }
        "recover" => {
            let t = Instant::now();
            let (ledger, recovery) =
                SideEffectLedger::open(arg(1), SyncPolicy::Full, Some(&KEY)).expect("open");
            let ns = t.elapsed().as_nanos();
            let head = ledger.head().expect("head");
            println!(
                r#"{{"recover_ns":{ns},"entries":{},"dropped_bytes":{},"in_doubt":{}}}"#,
                head.size,
                recovery.dropped_bytes,
                recovery.in_doubt.len()
            );
        }
        other => panic!("unknown mode {other}"),
    }
}
