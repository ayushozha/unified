use super::*;
use crate::{CallbackReplay, Limits};
use futures::executor::block_on;
use std::{
    cell::Cell,
    fs,
    path::PathBuf,
    sync::{Arc, Barrier},
};

const KEY: Hash = [7; 32];
const TASK: TaskId = TaskId(1);
const LIMITS: Limits = Limits {
    bytes: 1 << 16,
    events: 1_000,
};

fn temp() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temporary directory");
    let path = dir.path().join("effects.wlkl");
    (dir, path)
}

fn open(path: &Path, key: Option<&Hash>) -> (SideEffectLedger, Recovery) {
    SideEffectLedger::open(path, SyncPolicy::None, key).expect("open")
}

/// Write `n` completed effects and one in-doubt intent.
fn populate(path: &Path, key: Option<&Hash>, n: u64) -> Head {
    let (ledger, _) = open(path, key);
    for turn in 0..n {
        let Recorded::New(seq) = ledger
            .begin(
                EffectKey::new("agent", "main", turn, "email", b"to=a"),
                "email",
                b"to=a",
            )
            .expect("begin")
        else {
            panic!("fresh key")
        };
        ledger.finish(seq, Status::Value, b"sent").expect("finish");
    }
    ledger
        .begin(EffectKey::new("agent", "main", n, "pay", b"5"), "pay", b"5")
        .expect("intent");
    ledger.head().expect("head")
}

/// RFC 9162 section 2.1.1, computed from the leaves with no shortcuts.
fn naive_root(leaves: &[Hash]) -> Hash {
    match leaves.len() {
        0 => Sha256::digest([]).into(),
        1 => leaves[0],
        n => {
            let k = split(n as u64) as usize;
            node_hash(&naive_root(&leaves[..k]), &naive_root(&leaves[k..]))
        }
    }
}

#[test]
fn reopen_restores_head_index_and_in_doubt_intents() {
    let (_dir, path) = temp();
    let head = populate(&path, None, 5);
    assert_eq!(head.size, 11);
    let (ledger, recovery) = open(&path, None);
    assert_eq!(recovery.entries, 11);
    assert_eq!(recovery.dropped_bytes, 0);
    assert_eq!(recovery.in_doubt, vec![10]);
    assert_eq!(ledger.head().expect("head"), head);
    let key = EffectKey::new("agent", "main", 2, "email", b"to=a");
    assert_eq!(
        ledger.lookup(&key).expect("lookup"),
        Some((4, EffectState::Completed(Status::Value)))
    );
    let audit = verify_file(&path, None).expect("audit");
    assert_eq!(audit.head, head);
    assert_eq!(audit.records.len(), 11);
    assert_eq!(audit.torn_bytes, 0);
}

#[test]
fn duplicate_keys_unknown_and_resolved_intents_are_refused() {
    let (_dir, path) = temp();
    let (ledger, _) = open(&path, None);
    let key = EffectKey::new("a", "b", 1, "t", b"r");
    assert_eq!(ledger.begin(key.clone(), "t", b"r"), Ok(Recorded::New(0)));
    assert_eq!(
        ledger.begin(key.clone(), "t", b"r"),
        Ok(Recorded::Existing {
            seq: 0,
            state: EffectState::InDoubt
        })
    );
    assert_eq!(
        ledger.finish(5, Status::Value, b""),
        Err(LedgerError::UnknownIntent)
    );
    assert_eq!(ledger.finish(0, Status::Exception, b""), Ok(1));
    assert_eq!(
        ledger.finish(1, Status::Value, b""),
        Err(LedgerError::UnknownIntent)
    );
    assert_eq!(
        ledger.finish(0, Status::Value, b""),
        Err(LedgerError::AlreadyResolved)
    );
    let long = "x".repeat(MAX_NAME + 1);
    assert_eq!(
        ledger.begin(EffectKey::new(&long, "b", 1, "t", b"r"), "t", b"r"),
        Err(LedgerError::Limit)
    );
    assert_eq!(
        ledger.begin(EffectKey::new("a", "b", 2, &long, b"r"), &long, b"r"),
        Err(LedgerError::Limit)
    );
    assert_eq!(ledger.head().expect("head").size, 2);
    // Length framing: moving a byte between tool and request changes the key.
    assert_ne!(
        call_hash(b"s", 0, b"ab", b"c"),
        call_hash(b"s", 0, b"a", b"bc")
    );
    // Same digest as wasmer_rl.cassette.call_key(b"agent-7", 3, b"send_email", b'{"to":1}').
    assert_eq!(
        EffectKey::new("agent-7", "any-branch", 3, "send_email", br#"{"to":1}"#).call_hash,
        hex("68c32d4e6987fbc2eb953130e4d84aac5b17be9400280ab38d3068f3abbb3882")
    );
}

#[test]
fn second_writer_is_locked_out() {
    let (_dir, path) = temp();
    let (_ledger, _) = open(&path, None);
    assert!(matches!(
        SideEffectLedger::open(&path, SyncPolicy::None, None),
        Err(LedgerError::Locked)
    ));
}

#[test]
fn every_single_byte_edit_is_detected() {
    for key in [None, Some(&KEY)] {
        let (_dir, path) = temp();
        let head = populate(&path, key, 3);
        let clean = fs::read(&path).expect("read");
        for i in 0..clean.len() {
            for flip in [0x01u8, 0x80] {
                let mut bytes = clean.clone();
                bytes[i] ^= flip;
                fs::write(&path, &bytes).expect("write");
                // Detected means: the audit fails, or it no longer matches
                // the saved head, or it reports a torn tail.
                let caught = match verify_file(&path, key) {
                    Err(_) => true,
                    Ok(audit) => audit.head != head || audit.torn_bytes > 0,
                };
                assert!(caught, "byte {i} ^ {flip:#x} with key {key:?}");
            }
        }
        // Without the key, a keyed file fails from the first frame.
        fs::write(&path, &clean).expect("restore");
        if key.is_some() {
            assert_eq!(
                verify_file(&path, None).map(|_| ()),
                Err(LedgerError::Tampered { offset: 8 })
            );
        }
    }
}

#[test]
fn an_edited_payload_is_reported_and_the_file_is_not_trimmed() {
    let (_dir, path) = temp();
    populate(&path, Some(&KEY), 3);
    let mut bytes = fs::read(&path).expect("read");
    // Change the turn number of the first intent. The payload still decodes.
    let turn = MAGIC.len() + LEN + 1 + 1 + 5 + 1 + 4;
    bytes[turn] ^= 1;
    fs::write(&path, &bytes).expect("write");
    assert!(matches!(
        SideEffectLedger::open(&path, SyncPolicy::None, Some(&KEY)),
        Err(LedgerError::Tampered { offset: 8 })
    ));
    assert_eq!(fs::read(&path).expect("read"), bytes);
}

#[test]
fn damage_before_the_last_batch_is_never_trimmed() {
    let (_dir, path) = temp();
    let (ledger, _) = open(&path, None);
    // About 1.3 MiB of frames, more than one batch.
    for turn in 0..12_000 {
        ledger
            .begin(EffectKey::new("agent", "main", turn, "t", b""), "t", b"")
            .expect("begin");
    }
    drop(ledger);
    let mut bytes = fs::read(&path).expect("read");
    assert!(bytes.len() > MAX_BATCH + 1024);
    bytes[MAGIC.len()..MAGIC.len() + LEN].copy_from_slice(&u32::MAX.to_le_bytes());
    fs::write(&path, &bytes).expect("write");
    assert!(matches!(
        SideEffectLedger::open(&path, SyncPolicy::None, None),
        Err(LedgerError::Corrupt { offset: 8 })
    ));
    assert_eq!(fs::read(&path).expect("read").len(), bytes.len());
}

#[test]
fn a_torn_final_write_is_trimmed_and_appends_continue() {
    let (_dir, path) = temp();
    let head = populate(&path, Some(&KEY), 2);
    let clean = fs::read(&path).expect("read");
    // One more acknowledged-later frame, then cut it at every byte or zero it.
    {
        let (ledger, _) = open(&path, Some(&KEY));
        ledger
            .finish(head.size - 1, Status::Value, b"ok")
            .expect("finish");
    }
    let full = fs::read(&path).expect("read");
    let mut torn: Vec<Vec<u8>> = (clean.len() + 1..full.len())
        .map(|cut| full[..cut].to_vec())
        .collect();
    let mut zeroed = full.clone();
    zeroed[clean.len()..].fill(0);
    torn.push(zeroed);
    let mut half = full.clone();
    half[full.len() - HASH..].fill(0);
    torn.push(half);
    for (case, bytes) in torn.into_iter().enumerate() {
        fs::write(&path, &bytes).expect("write");
        let (ledger, recovery) = open(&path, Some(&KEY));
        assert_eq!(recovery.entries, head.size, "case {case}");
        assert_eq!(recovery.dropped_bytes, (bytes.len() - clean.len()) as u64);
        assert_eq!(recovery.in_doubt, vec![head.size - 1]);
        assert_eq!(ledger.head().expect("head"), head);
        assert_eq!(fs::read(&path).expect("read"), clean);
        ledger
            .finish(head.size - 1, Status::Value, b"ok")
            .expect("resume");
        drop(ledger);
        // Same entries; only the outcome's wall-clock time differs.
        let audit = verify_file(&path, Some(&KEY)).expect("audit");
        assert_eq!(audit.head.size, head.size + 1, "case {case}");
        assert_eq!(audit.torn_bytes, 0);
        assert_eq!(fs::read(&path).expect("read").len(), full.len());
    }
}

#[test]
fn concurrent_appenders_share_flushes_without_loss_or_duplicates() {
    const THREADS: u64 = 16;
    const EACH: u64 = 200;
    let (_dir, path) = temp();
    let (ledger, _) = open(&path, Some(&KEY));
    let ledger = Arc::new(ledger);
    let start = Arc::new(Barrier::new(THREADS as usize));
    let workers: Vec<_> = (0..THREADS)
        .map(|t| {
            let (ledger, start) = (ledger.clone(), start.clone());
            std::thread::spawn(move || {
                start.wait();
                let branch = format!("fork-{t}");
                let mut seqs = Vec::new();
                for turn in 0..EACH {
                    let key = EffectKey::new("agent", &branch, turn, "email", b"x");
                    let Ok(Recorded::New(seq)) = ledger.begin(key.clone(), "email", b"x") else {
                        panic!("fresh key");
                    };
                    // A racing duplicate from the same thread returns the entry.
                    assert!(matches!(
                        ledger.begin(key, "email", b"x"),
                        Ok(Recorded::Existing { seq: s, .. }) if s == seq
                    ));
                    seqs.push(seq);
                    seqs.push(ledger.finish(seq, Status::Value, b"").expect("finish"));
                }
                seqs
            })
        })
        .collect();
    let mut all: Vec<u64> = workers
        .into_iter()
        .flat_map(|w| w.join().expect("worker"))
        .collect();
    all.sort_unstable();
    assert_eq!(all, (0..THREADS * EACH * 2).collect::<Vec<_>>());
    let head = ledger.head().expect("head");
    assert_eq!(ledger.in_doubt().expect("doubt"), Vec::<u64>::new());
    drop(ledger);
    let audit = verify_file(&path, Some(&KEY)).expect("audit");
    assert_eq!(audit.head, head);
    let (_, recovery) = open(&path, Some(&KEY));
    assert_eq!(recovery.entries, THREADS * EACH * 2);
}

#[test]
fn inclusion_proofs_match_rfc_9162_for_every_size_and_index() {
    let (_dir, path) = temp();
    let (ledger, _) = open(&path, None);
    for turn in 0..70 {
        ledger
            .begin(EffectKey::new("a", "b", turn, "t", b""), "t", b"")
            .expect("begin");
    }
    let leaves: Vec<Hash> = verify_file(&path, None)
        .expect("audit")
        .records
        .iter()
        .map(|r| leaf_hash(&bincode::encode_to_vec(r, standard()).expect("encode")))
        .collect();
    assert_eq!(ledger.head().expect("head").root, naive_root(&leaves));
    for size in 1..=70u64 {
        let root = naive_root(&leaves[..size as usize]);
        for index in 0..size {
            let proof = ledger.prove(index, size).expect("prove");
            assert_eq!(proof.leaf, leaves[index as usize]);
            assert!(proof.path.len() <= 7);
            assert!(verify_inclusion(&proof, &root), "{index} of {size}");
            let mut forged = proof.clone();
            forged.leaf[0] ^= 1;
            assert!(!verify_inclusion(&forged, &root));
            let mut moved = proof.clone();
            moved.index = (index + 1) % size;
            assert!(size == 1 || !verify_inclusion(&moved, &root));
        }
    }
    assert_eq!(ledger.prove(70, 70), Err(LedgerError::OutOfRange));
    assert_eq!(ledger.prove(0, 71), Err(LedgerError::OutOfRange));
}

#[test]
fn a_creation_torn_inside_the_header_is_restarted() {
    let (_dir, path) = temp();
    fs::write(&path, &MAGIC[..3]).expect("write");
    let (_ledger, recovery) = open(&path, None);
    assert_eq!(recovery.entries, 0);
    assert_eq!(fs::read(&path).expect("read"), MAGIC);
    drop(_ledger);
    fs::write(&path, b"not a ledger").expect("write");
    assert!(matches!(
        SideEffectLedger::open(&path, SyncPolicy::None, None),
        Err(LedgerError::Unsupported)
    ));
}

#[test]
fn effect_hook_runs_the_provider_once_and_replay_never_reaches_it() {
    let (_dir, path) = temp();
    let (ledger, _) = open(&path, Some(&KEY));
    let tape = Recorder::new(LIMITS).expect("tape");
    let calls = Cell::new(0);
    let origin = Origin {
        agent: "agent",
        branch: "main",
        turn: 3,
    };
    let send = || async {
        calls.set(calls.get() + 1);
        Reply::Value(b"msg-42".to_vec())
    };
    let reply = block_on(tape.external_effect(&ledger, origin, TASK, "email", b"to=a", send));
    assert_eq!(reply, Ok(Reply::Value(b"msg-42".to_vec())));
    // The same turn again, as after a rewind without the tape: refused.
    assert_eq!(
        block_on(tape.external_effect(&ledger, origin, TASK, "email", b"to=a", send)),
        Err(EffectError::AlreadyRecorded {
            seq: 0,
            state: EffectState::Completed(Status::Value)
        })
    );
    assert_eq!(calls.get(), 1);
    // A replay after rewind reads the tape: no provider, no ledger entry.
    let before = ledger.head().expect("head");
    let exported = tape.export().expect("complete");
    let mut replay = CallbackReplay::new(&exported, LIMITS).expect("tape");
    let id = replay.start(TASK, "email", b"to=a").expect("same call");
    assert_eq!(replay.finish(id), Ok(Reply::Value(&b"msg-42"[..])));
    assert_eq!(ledger.head().expect("head"), before);
    // A fork on another branch is a new, separate effect.
    let fork = Origin {
        branch: "fork-1",
        ..origin
    };
    let forked = block_on(tape.external_effect(&ledger, fork, TASK, "email", b"to=a", send));
    assert!(forked.is_ok());
    assert_eq!(calls.get(), 2);
    ledger.flush().expect("flush deferred outcome");
    let audit = verify_file(&path, Some(&KEY)).expect("audit");
    assert_eq!(audit.records.len(), 4);
    let Record::Outcome { reply_hash, .. } = &audit.records[1] else {
        panic!("outcome")
    };
    assert_eq!(reply_hash[..], Sha256::digest(b"msg-42")[..]);
}

#[test]
fn effect_hook_closes_refused_calls_and_keeps_cancelled_ones_in_doubt() {
    let (_dir, path) = temp();
    let (ledger, _) = open(&path, None);
    let calls = Cell::new(0);
    let send = || async {
        calls.set(calls.get() + 1);
        Reply::Value(Vec::new())
    };
    let origin = Origin {
        agent: "a",
        branch: "b",
        turn: 0,
    };
    // A tape too small for the call refuses before dispatch.
    let tiny = Recorder::new(Limits {
        bytes: 40,
        events: 1,
    })
    .expect("tape");
    assert!(matches!(
        block_on(tiny.external_effect(&ledger, origin, TASK, "pay", b"5", send)),
        Err(EffectError::Refused { intent: 0, .. })
    ));
    assert_eq!(calls.get(), 0);
    assert_eq!(
        ledger.lookup(&EffectKey::new("a", "b", 0, "pay", b"5")),
        Ok(Some((0, EffectState::Completed(Status::NotDispatched))))
    );
    // A future dropped while the provider is running stays in doubt.
    let tape = Recorder::new(LIMITS).expect("tape");
    let next = Origin { turn: 1, ..origin };
    let pending = tape.external_effect(&ledger, next, TASK, "pay", b"5", || {
        std::future::pending::<Reply<Vec<u8>>>()
    });
    let mut pending = Box::pin(pending);
    let waker = futures::task::noop_waker();
    let mut cx = std::task::Context::from_waker(&waker);
    assert!(pending.as_mut().poll(&mut cx).is_pending());
    drop(pending);
    assert_eq!(ledger.in_doubt(), Ok(vec![2]));
    drop(ledger);
    let (_, recovery) = open(&path, None);
    assert_eq!(recovery.in_doubt, vec![2]);
}

#[test]
fn files_larger_than_one_read_window_reopen_and_trim_exactly() {
    let (_dir, path) = temp();
    let (ledger, _) = open(&path, Some(&KEY));
    // About 3 MiB: several read windows, with frames crossing each boundary.
    for turn in 0..24_000 {
        ledger
            .begin(EffectKey::new("agent", "main", turn, "t", b""), "t", b"")
            .expect("begin");
    }
    let head = ledger.head().expect("head");
    drop(ledger);
    let full = fs::read(&path).expect("read");
    assert!(full.len() > 2 * CHUNK);
    fs::write(&path, &full[..full.len() - 7]).expect("tear");
    let (ledger, recovery) = open(&path, Some(&KEY));
    assert_eq!(recovery.entries, head.size - 1);
    // Only the last frame goes: the file now ends where that frame began.
    let kept = fs::read(&path).expect("read").len();
    assert_eq!(recovery.dropped_bytes, (full.len() - 7 - kept) as u64);
    assert_eq!(&full[..kept], &fs::read(&path).expect("read")[..]);
    assert!(recovery.dropped_bytes < (LEN + MAX_PAYLOAD + HASH) as u64);
    assert_eq!(ledger.head().expect("head").size, head.size - 1);
}

#[test]
fn a_deferred_outcome_lost_in_a_crash_leaves_the_effect_in_doubt() {
    let (dir, path) = temp();
    let (ledger, _) = open(&path, None);
    let Ok(Recorded::New(seq)) =
        ledger.begin(EffectKey::new("a", "b", 0, "pay", b"5"), "pay", b"5")
    else {
        panic!("fresh key")
    };
    assert_eq!(ledger.finish_deferred(seq, Status::Value, b"ok"), Ok(1));
    // In memory the effect is complete; on disk only the intent exists.
    assert_eq!(
        ledger.lookup(&EffectKey::new("a", "b", 0, "pay", b"5")),
        Ok(Some((0, EffectState::Completed(Status::Value))))
    );
    assert_eq!(ledger.head().expect("head").size, 1);
    let crashed = dir.path().join("crashed.wlkl");
    fs::copy(&path, &crashed).expect("copy disk state");
    let (_, recovery) = open(&crashed, None);
    assert_eq!(recovery.in_doubt, vec![0]);
    // The next append carries the outcome in the same flush.
    ledger
        .begin(EffectKey::new("a", "b", 1, "pay", b"5"), "pay", b"5")
        .expect("next");
    assert_eq!(verify_file(&path, None).expect("audit").records.len(), 3);
    assert_eq!(ledger.finish_deferred(2, Status::Value, b""), Ok(3));
    drop(ledger);
    let (_, recovery) = open(&path, None);
    assert_eq!((recovery.entries, recovery.in_doubt.len()), (4, 0));
}

fn hex(text: &str) -> Hash {
    let mut out = [0; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("hex");
    }
    out
}
