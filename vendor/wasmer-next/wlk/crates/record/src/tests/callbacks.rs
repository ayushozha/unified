use super::*;
use futures::FutureExt as _;
use std::cell::Cell;
const TASK: TaskId = TaskId(17);

#[test]
fn replay_distinguishes_equal_inputs_and_never_reenters_the_provider() {
    let log = Recorder::new(LIMITS).unwrap();
    let calls = Cell::new(0);
    let input = b"private input for host only";
    let replies = [
        Reply::Value(vec![]),
        Reply::Exception(vec![0, 255, 1]),
        Reply::Missing,
        Reply::Value(b"changed".to_vec()),
    ];
    for reply in &replies {
        let actual = block_on(log.external_lookup(TASK, "lookup", input, || async {
            calls.set(calls.get() + 1);
            reply.clone()
        }))
        .unwrap();
        assert_eq!(actual, *reply);
        log.step(TASK, b"", b"", b"changed").unwrap();
    }
    let tape = log.export().unwrap();
    assert!(!tape.windows(input.len()).any(|w| w == input));
    let mut replay = CallbackReplay::new(&tape, LIMITS).unwrap();
    assert_eq!(
        replay.start(TaskId(18), "lookup", input),
        Err(Divergence::WrongRequest)
    );
    assert_eq!(
        replay.start(TASK, "other", input),
        Err(Divergence::WrongRequest)
    );
    assert_eq!(
        replay.start(TASK, "lookup", b""),
        Err(Divergence::WrongRequest)
    );
    let mut branch = replay.clone();
    for reply in &replies {
        let id = replay.start(TASK, "lookup", input).unwrap();
        assert_eq!(replay.finish(id + 1), Err(Divergence::WrongCompletion));
        assert_eq!(replay.finish(id), Ok(reply.as_bytes()));
    }
    assert!(replay.is_finished());
    assert_eq!(
        replay.start(TASK, "lookup", input),
        Err(Divergence::Exhausted)
    );
    assert!(!branch.is_finished());
    let id = branch.start(TASK, "lookup", input).unwrap();
    assert_eq!(branch.finish(id), Ok(Reply::Value(&[][..])));
    assert_eq!(calls.get(), replies.len());
}

#[test]
fn interleaved_callbacks_keep_their_own_reply_and_cancellation() {
    let log = Recorder::new(LIMITS).unwrap();
    let started = Cell::new(0);
    let pending = || {
        log.external_lookup(TASK, "slow", b"", || {
            started.set(started.get() + 1);
            std::future::pending()
        })
    };
    drop(pending());
    assert_eq!(started.get(), 0);
    let mut first = Box::pin(pending());
    assert!(first.as_mut().now_or_never().is_none());
    assert_eq!(log.export(), Err(Error::Pending));
    block_on(log.external_lookup(TASK, "fast", b"2", || async {
        log.step(TASK, b"nested", b"", b"").unwrap();
        Reply::Value(vec![42])
    }))
    .unwrap();
    drop(first);
    let tape = log.export().unwrap();
    let mut replay = CallbackReplay::new(&tape, LIMITS).unwrap();
    let one = replay.start(TASK, "slow", b"").unwrap();
    assert_eq!(replay.finish(one), Err(Divergence::OutOfOrder));
    let two = replay.start(TASK, "fast", b"2").unwrap();
    assert_eq!(replay.finish(one), Err(Divergence::WrongCompletion));
    assert_eq!(replay.finish(two), Ok(Reply::Value(&[42][..])));
    assert_eq!(replay.finish(one), Ok(Reply::Cancelled));
    assert_eq!(started.get(), 1);
    assert!(replay.is_finished());
}

#[test]
fn overflow_distinguishes_whether_a_side_effect_already_ran() {
    let too_short = Recorder::new(Limits {
        events: 1,
        ..LIMITS
    })
    .unwrap();
    let calls = Cell::new(0);
    let invoke = || async {
        calls.set(calls.get() + 1);
        Reply::Value(vec![7; LIMITS.bytes])
    };
    assert_eq!(
        block_on(too_short.external_lookup(TASK, "write", b"", invoke)),
        Err(CallbackError::BeforeCall(Error::Limit))
    );
    assert_eq!(calls.get(), 0);
    let log = Recorder::new(LIMITS).unwrap();
    assert_eq!(
        block_on(log.external_lookup(TASK, "write", b"", invoke)),
        Err(CallbackError::AfterCall {
            error: Error::Limit,
            reply: Reply::Value(vec![7; LIMITS.bytes])
        })
    );
    assert_eq!(
        block_on(log.external_lookup(TASK, "write", b"", invoke)),
        Err(CallbackError::BeforeCall(Error::Limit))
    );
    assert_eq!(calls.get(), 1);
    assert_eq!(log.export(), Err(Error::Limit));
}

#[test]
fn a_host_reply_cannot_settle_a_kernel_call_or_the_reverse() {
    let guest = Event::Enter {
        task: 3,
        operation: Operation::StartupSize,
        args: [0; 6],
    };
    let host = Event::HostCall {
        task: 3,
        name: "tool",
        request_hash: [0; 32],
    };
    let guest_reply = Event::Exit {
        entry: 0,
        outcome: Outcome::Value(0),
    };
    let host_reply = Event::HostReply {
        entry: 0,
        reply: Reply::Missing,
    };
    for pair in [[guest, host_reply], [host, guest_reply]] {
        let mut bytes = MAGIC.to_vec();
        bytes.extend(bincode::encode_to_vec(pair, standard()).unwrap());
        assert_eq!(decode(&seal(bytes), LIMITS), Err(Error::Corrupt));
    }
}
