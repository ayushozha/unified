//! AGT-17: irreversible host calls made by a branchable world. The ledger is
//! host-owned, so rewinding or forking the world never removes or repeats an
//! entry, and a replay after rewind never reaches the provider.
use futures::executor::block_on;
use std::cell::Cell;
use wasmer_world::{Limits, Program, Value, World};
use wlk_record::{
    CallbackReplay, Limits as TapeLimits, Recorder, Reply,
    ledger::{EffectError, EffectState, Origin, SideEffectLedger, Status, SyncPolicy, verify_file},
};
use wlk_syscalls::TaskId;

const SOURCE: &[u8] = include_bytes!("fixtures/counter.wat");
const TAPE: TapeLimits = TapeLimits {
    bytes: 1 << 16,
    events: 1_000,
};
const TASK: TaskId = TaskId(1);
const KEY: [u8; 32] = [9; 32];

/// The guest decides what to send; the host performs it.
fn act(world: &mut World, input: i32) -> Vec<u8> {
    match &*world.call("step", &[Value::I32(input)]).unwrap() {
        [Value::I32(n)] => n.to_le_bytes().to_vec(),
        other => panic!("unexpected result {other:?}"),
    }
}

#[test]
fn rewind_and_fork_never_remove_or_duplicate_ledger_entries() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("effects.wlkl");
    let (ledger, _) = SideEffectLedger::open(&path, SyncPolicy::Full, Some(&KEY)).unwrap();
    let program = Program::compile(
        SOURCE,
        Limits {
            pages: 2,
            fuel: 1000,
        },
    )
    .unwrap();
    let mut main = program.create();
    let tape = Recorder::new(TAPE).unwrap();
    let sent = Cell::new(0);
    let send = || async {
        sent.set(sent.get() + 1);
        Reply::Value(b"queued".to_vec())
    };
    let origin = |branch, turn| Origin {
        agent: "agent-7",
        branch,
        turn,
    };

    let mut saved = None;
    let mut requests = Vec::new();
    for turn in 0..5 {
        if turn == 3 {
            saved = Some(main.snapshot());
        }
        let request = act(&mut main, 1);
        let reply = block_on(tape.external_effect(
            &ledger,
            origin("main", turn),
            TASK,
            "email",
            &request,
            send,
        ));
        assert_eq!(reply.unwrap(), Reply::Value(b"queued".to_vec()));
        requests.push(request);
    }
    let saved = saved.unwrap();
    // The last outcome is deferred to the next flush; force it for the check.
    ledger.flush().unwrap();
    let after_live = ledger.head().unwrap();
    assert_eq!((after_live.size, sent.get()), (10, 5));

    // Rewind and replay from the tape: same guest requests, no provider, no entry.
    main.rewind(&saved).unwrap();
    let exported = tape.export().unwrap();
    let mut replay = CallbackReplay::new(&exported, TAPE).unwrap();
    for (turn, expected) in requests.iter().enumerate() {
        let id = replay.start(TASK, "email", expected).unwrap();
        assert_eq!(replay.finish(id).unwrap(), Reply::Value(&b"queued"[..]));
        if turn >= 3 {
            assert_eq!(&act(&mut main, 1), expected);
        }
    }
    assert!(replay.is_finished());
    assert_eq!(ledger.head().unwrap(), after_live);

    // Rewind and run live again without the tape: the ledger refuses the repeat.
    main.rewind(&saved).unwrap();
    for turn in 3..5 {
        let request = act(&mut main, 1);
        let again = block_on(tape.external_effect(
            &ledger,
            origin("main", turn),
            TASK,
            "email",
            &request,
            send,
        ));
        assert!(matches!(
            again,
            Err(EffectError::AlreadyRecorded {
                state: EffectState::Completed(Status::Value),
                ..
            })
        ));
    }
    assert_eq!((ledger.head().unwrap(), sent.get()), (after_live, 5));

    // A fork diverges and its effects are new entries on its own branch.
    let mut fork = main.fork();
    fork.rewind(&saved).unwrap();
    for turn in 3..5 {
        let request = act(&mut fork, 2);
        assert!(!requests.contains(&request));
        block_on(tape.external_effect(
            &ledger,
            origin("fork-1", turn),
            TASK,
            "email",
            &request,
            send,
        ))
        .unwrap();
    }
    ledger.flush().unwrap();
    let final_head = ledger.head().unwrap();
    assert_eq!((final_head.size, sent.get()), (14, 7));
    drop(ledger);

    // The file alone tells the full story after the process is gone.
    let audit = verify_file(&path, Some(&KEY)).unwrap();
    assert_eq!(audit.head, final_head);
    let (reopened, recovery) = SideEffectLedger::open(&path, SyncPolicy::Full, Some(&KEY)).unwrap();
    assert_eq!(recovery.entries, 14);
    assert!(recovery.in_doubt.is_empty());
    let proof = reopened.prove(0, final_head.size).unwrap();
    assert!(wlk_record::ledger::verify_inclusion(
        &proof,
        &final_head.root
    ));
}
