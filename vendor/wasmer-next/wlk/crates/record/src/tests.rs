use super::*;
use futures::executor::block_on;
use wlk_syscalls::{
    Errno, Fault, Fd, Layered, LocalFuture, SysErr, UserMemory, UserSliceMut, copied,
};

const LIMITS: Limits = Limits {
    bytes: 4096,
    events: 100,
};

struct NoMemory;
impl UserMemory for NoMemory {
    fn read<'a>(&'a self, _: u32, _: &'a mut [u8]) -> LocalFuture<'a, Result<(), Fault>> {
        copied(Err(Fault))
    }
    fn write<'a>(&'a self, _: u32, _: &'a [u8]) -> LocalFuture<'a, Result<(), Fault>> {
        copied(Err(Fault))
    }
    fn size(&self) -> LocalFuture<'_, u64> {
        Box::pin(async { 0 })
    }
    fn grow(&self, _: u32) -> LocalFuture<'_, Option<u64>> {
        Box::pin(async { None })
    }
}

struct Service;
impl Syscalls for Service {
    fn getpid<'a>(&'a self, _: &'a Caller<'_>) -> MaybeFuture<'a, SysResult<i32>> {
        MaybeFuture::Ready(Ok(41))
    }
    fn read<'a>(
        &'a self,
        _: &'a Caller<'_>,
        _: Fd,
        _: UserSliceMut,
    ) -> MaybeFuture<'a, SysResult<u32>> {
        MaybeFuture::Future(Box::pin(async { Err(SysErr::RestartNoHand) }))
    }
}

#[test]
fn cancellation_and_interleaved_completion_keep_entry_order() {
    let stack = Layered::new(Recorder::new(LIMITS).unwrap(), Service);
    let a = Caller::new(TaskId(3), &NoMemory);
    let b = Caller::new(TaskId(4), &NoMemory);
    let pending = stack.read(&a, Fd(0), UserSliceMut::new(20, 5));
    let later = stack.read(&b, Fd(2), UserSliceMut::new(30, 9));
    assert_eq!(stack.layer.export(), Err(Error::Pending));
    assert_eq!(block_on(later), Err(SysErr::RestartNoHand));
    assert!(matches!(stack.getpid(&b), MaybeFuture::Ready(Ok(41))));
    drop(pending);
    let tape = stack.layer.export().unwrap();
    let events = decode(&tape, LIMITS).unwrap();
    assert!(matches!(events[0], Event::Enter { task: 3, .. }));
    assert!(matches!(events[1], Event::Enter { task: 4, .. }));
    assert_eq!(
        events[2],
        Event::Exit {
            entry: 1,
            outcome: Outcome::RestartNoHand
        }
    );
    assert_eq!(
        events[4],
        Event::Exit {
            entry: 3,
            outcome: Outcome::Value(41)
        }
    );
    assert_eq!(
        events[5],
        Event::Exit {
            entry: 0,
            outcome: Outcome::Cancelled
        }
    );
}

#[test]
fn compact_tape_round_trips_exact_bytes_and_stays_private() {
    let make = || Recorder::new(LIMITS).unwrap();
    let record = || {
        let log = make();
        log.step(TaskId(3), b"", b"\0\xFF", b"xyz").unwrap();
        log.export().unwrap()
    };
    let tape = record();
    assert_eq!(tape, record());
    assert_eq!(
        decode(&tape, LIMITS).unwrap(),
        [Event::Step {
            task: 3,
            input: b"",
            output: b"\0\xff",
            delta: b"xyz"
        }]
    );
    assert!(
        decode(&make().export().unwrap(), LIMITS)
            .unwrap()
            .is_empty()
    );
    let exact = Limits {
        events: 1,
        bytes: tape.len(),
    };
    assert!(decode(&tape, exact).is_ok());
    assert_eq!(
        decode(
            &tape,
            Limits {
                bytes: tape.len() - 1,
                ..exact
            }
        ),
        Err(Error::Limit)
    );
    assert_eq!(
        decode(&tape, Limits { events: 0, ..exact }),
        Err(Error::Limit)
    );
    let log = Recorder::new(exact).unwrap();
    log.step(TaskId(3), b"", b"\0\xff", b"xyz").unwrap();
    assert_eq!(log.export().unwrap(), tape);
}

#[test]
fn capacity_failure_never_replaces_syscall_results_or_exports_a_prefix() {
    let caller = Caller::new(TaskId(1), &NoMemory);
    for limits in [
        Limits {
            events: 1,
            ..LIMITS
        },
        Limits {
            bytes: MAGIC.len() + DIGEST + 3,
            ..LIMITS
        },
    ] {
        let stack = Layered::new(Recorder::new(limits).unwrap(), Service);
        assert_eq!(block_on(stack.getpid(&caller)), Ok(41));
        assert_eq!(block_on(stack.getpid(&caller)), Ok(41));
        assert_eq!(stack.layer.export(), Err(Error::Limit));
        assert_eq!(
            stack.layer.step(TaskId(1), b"", b"", b""),
            Err(Error::Limit)
        );
    }
    assert!(matches!(
        Recorder::new(Limits { bytes: 0, ..LIMITS }),
        Err(Error::Limit)
    ));
    let log = Recorder::new(LIMITS).unwrap();
    assert_eq!(log.step(TaskId(1), &[0; 4096], b"", b""), Err(Error::Limit));
    assert_eq!(log.export(), Err(Error::Limit));
}

fn seal(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.extend_from_slice(&Sha256::digest(&bytes));
    bytes
}

#[test]
fn rejects_truncation_bit_flips_unknown_versions_and_corrupt_lengths() {
    let log = Recorder::new(LIMITS).unwrap();
    log.step(TaskId(1), b"input", b"output", b"diff").unwrap();
    let tape = log.export().unwrap();
    for end in 0..tape.len() {
        assert!(decode(&tape[..end], LIMITS).is_err());
        let mut bad = tape.clone();
        bad[end] ^= 1;
        assert!(decode(&bad, LIMITS).is_err());
    }
    let mut extra = tape[..tape.len() - DIGEST].to_vec();
    extra.push(255);
    assert_eq!(decode(&seal(extra), LIMITS), Err(Error::Corrupt));
    let mut bad = MAGIC.to_vec();
    // Step, task 1, bincode u64 marker and a length far beyond the data.
    bad.extend_from_slice(&[2, 1, 253]);
    bad.extend_from_slice(&u64::MAX.to_le_bytes());
    assert_eq!(decode(&seal(bad), LIMITS), Err(Error::Corrupt));
}

#[test]
fn rejects_unmatched_or_duplicate_returns_even_with_a_fresh_digest() {
    let entry = Event::Enter {
        task: 0,
        operation: Operation::StartupSize,
        args: [0; 6],
    };
    let exit = Event::Exit {
        entry: 0,
        outcome: Outcome::Value(0),
    };
    for events in [vec![&entry], vec![&exit], vec![&entry, &exit, &exit]] {
        let mut body = MAGIC.to_vec();
        for e in events {
            body.extend(bincode::encode_to_vec(e, standard()).unwrap());
        }
        assert_eq!(decode(&seal(body), LIMITS), Err(Error::Corrupt));
    }
}

#[test]
fn restart_unwind_and_errno_are_distinct() {
    let cases = [
        (SysErr::NamespaceBoundary, Outcome::NamespaceBoundary),
        (SysErr::NamespaceMutation, Outcome::NamespaceMutation),
        (SysErr::GuestUnwind, Outcome::GuestUnwind),
        (SysErr::Restart, Outcome::Restart),
        (SysErr::RestartNoIntr, Outcome::RestartNoIntr),
        (SysErr::RestartNoHand, Outcome::RestartNoHand),
        (SysErr::RestartBlock, Outcome::RestartBlock),
        (
            SysErr::Errno(Errno::EFAULT),
            Outcome::Errno(Errno::EFAULT.0),
        ),
    ];
    for (err, outcome) in cases {
        assert_eq!(Outcome::from(Err(err)), outcome);
    }
}

#[test]
fn distinguishes_extensions_and_keeps_the_seventh_argument() {
    let call = |env_| Syscall::ClosurePrepare {
        backing: 2,
        closure: 3,
        argument_types: wlk_syscalls::UserSlice::new(4, 5),
        result_types: wlk_syscalls::UserSlice::new(6, 7),
        env_,
    };
    assert_eq!(call(1).args(), call(2).args());
    assert_eq!(Operation::of(call(1)), Ok(Operation::ClosurePrepare(1)));
    assert_ne!(Operation::of(call(1)), Operation::of(call(2)));
    assert_eq!(
        Operation::of(Syscall::StartupSize),
        Ok(Operation::StartupSize)
    );
}

mod callbacks;
