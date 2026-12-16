//! End-to-end recording through kernel dispatch and actual pipe copies.
use super::{
    ipc::{get, machine, pipe, put},
    *,
};
use wlk_record::{Event, Limits, Operation, Outcome, Recorder, decode};
use wlk_syscalls::{Layered, Syscall};

const LIMITS: Limits = Limits {
    bytes: 4 << 20,
    events: 100_000,
};
const TX: u32 = 0x200;
const RX: u32 = 0x300;

fn transfer(stack: &impl Syscalls, caller: &Caller<'_>, pair: (Fd, Fd)) {
    assert_eq!(
        block_on(stack.write(caller, pair.1, UserSlice::new(TX, 8))),
        Ok(8)
    );
    assert_eq!(
        block_on(stack.read(caller, pair.0, UserSliceMut::new(RX, 8))),
        Ok(8)
    );
}

#[test]
fn recording_preserves_kernel_copies_errors_and_state() {
    let (kernel, task, memory) = machine();
    let caller = Caller::new(task, &memory);
    let pair = pipe(&kernel, &caller, OpenFlags::O_NONBLOCK);
    let stack = Layered::new(Recorder::new(LIMITS).expect("log"), kernel);
    let input = b"\0payload";
    put(&memory, TX, input);
    transfer(&stack, &caller, pair);
    let output = get(&memory, RX, 8);
    assert_eq!(output, input);
    stack
        .layer
        .step(task, input, &output, b"drained")
        .expect("step");

    // A bad descriptor wins over a bad pointer. Recording must not pre-read it.
    assert_eq!(
        block_on(stack.read(&caller, Fd(-1), UserSliceMut::new(u32::MAX, 4))),
        Err(SysErr::Errno(Errno::EBADF))
    );
    let tape = stack.layer.export().expect("finished");
    let events = decode(&tape, LIMITS).expect("valid");
    let write = Syscall::Write {
        fd: pair.1,
        buf: UserSlice::new(TX, 8),
    };
    assert_eq!(
        events[0],
        Event::Enter {
            task: task.0,
            operation: Operation::Linux(write.nr().expect("number")),
            args: write.args()
        }
    );
    assert_eq!(
        events[1],
        Event::Exit {
            entry: 0,
            outcome: Outcome::Value(8)
        }
    );
    assert_eq!(
        events[3],
        Event::Exit {
            entry: 2,
            outcome: Outcome::Value(8)
        }
    );
    assert_eq!(
        events[4],
        Event::Step {
            task: task.0,
            input,
            output: &output,
            delta: b"drained"
        }
    );
    assert_eq!(
        events[6],
        Event::Exit {
            entry: 5,
            outcome: Outcome::Errno(Errno::EBADF.0)
        }
    );
    assert_eq!(events.len(), 7);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "run with benchmarks/wlk/record.py on an idle Mac"]
fn measure_pipe() {
    use sha2::{Digest, Sha256};
    use std::time::Instant;

    const N: u64 = 16_384;
    let enabled = std::env::var_os("WLK_RECORD").is_some();
    let start = process_memory();
    let begin = Instant::now();
    let (kernel, task, memory) = machine();
    let caller = Caller::new(task, &memory);
    let pair = pipe(&kernel, &caller, OpenFlags::O_NONBLOCK);
    let stack = Layered::new(Recorder::new(LIMITS).expect("log"), kernel);
    let setup_ns = begin.elapsed().as_nanos();
    let mut sha = Sha256::new();
    let mut step = |i: u64| {
        let input = i.to_le_bytes();
        put(&memory, TX, &input);
        let now = Instant::now();
        if enabled {
            transfer(&stack, &caller, pair);
        } else {
            transfer(&stack.inner, &caller, pair);
        }
        let bytes = get(&memory, RX, 8);
        if enabled {
            stack
                .layer
                .step(task, &input, &bytes, b"drained")
                .expect("step");
        }
        let elapsed = now.elapsed().as_nanos();
        assert_eq!(bytes, input);
        sha.update(bytes);
        elapsed
    };
    let cold = step(0);
    let now = Instant::now();
    let warm: Vec<_> = (1..=N).map(&mut step).collect();
    let elapsed_ns = now.elapsed().as_nanos();
    let live = process_memory();
    let hash: [u8; 32] = sha.finalize().into();
    let (export_ns, length, tape_hash) = if enabled {
        let now = Instant::now();
        let tape = stack.layer.export().expect("complete");
        let export_ns = now.elapsed().as_nanos();
        let events = decode(&tape, LIMITS).expect("decode");
        assert_eq!(events.len(), 5 * (N as usize + 1));
        for (i, frame) in events.chunks_exact(5).enumerate() {
            let bytes = (i as u64).to_le_bytes();
            assert_eq!(
                frame[4],
                Event::Step {
                    task: task.0,
                    input: &bytes,
                    output: &bytes,
                    delta: b"drained"
                }
            );
            for j in [0, 2] {
                assert_eq!(
                    frame[j + 1],
                    Event::Exit {
                        entry: (5 * i + j) as u32,
                        outcome: Outcome::Value(8)
                    }
                );
            }
        }
        (
            export_ns,
            tape.len(),
            <[u8; 32]>::from(Sha256::digest(&tape)),
        )
    } else {
        (0, 0, [0; 32])
    };
    println!(
        r#"WLK_RESULT {{"setup_ns":{setup_ns},"cold":{cold},"warm":{warm:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{hash:?},"export_ns":{export_ns},"length":{length},"tape_hash":{tape_hash:?}}}"#
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "run with benchmarks/wlk/callback.py on an idle Mac"]
fn measure_callback() {
    use sha2::{Digest, Sha256};
    use std::{fs, io::Write, time::Instant};
    use wlk_record::{CallbackReplay, Reply};
    const N: u64 = 16_384;
    const TOOL: &str = "sha256";
    let path = std::env::var_os("WLK_TAPE").expect("temporary tape path");
    let replay = std::env::var_os("WLK_REPLAY").is_some();
    let start = process_memory();
    let begin = Instant::now();
    let log = Recorder::new(LIMITS).expect("log");
    let tape = replay.then(|| fs::read(&path).expect("recorded run"));
    let mut cursor = tape
        .as_deref()
        .map(|data| CallbackReplay::new(data, LIMITS).expect("valid tape"));
    let setup_ns = begin.elapsed().as_nanos();
    let task = TaskId(1);
    let mut calls = 0;
    let mut sha = Sha256::new();
    let mut step = |i: u64| {
        let input = i.to_le_bytes();
        let now = Instant::now();
        let value;
        let result = if let Some(c) = &mut cursor {
            let id = c.start(task, TOOL, &input).expect("request");
            c.finish(id).expect("matching completion")
        } else {
            value = block_on(log.external_lookup(task, TOOL, &input, || async {
                calls += 1;
                Reply::Value(Sha256::digest(input).to_vec())
            }))
            .expect("recorded reply");
            value.as_bytes()
        };
        let ns = now.elapsed().as_nanos();
        let Reply::Value(bytes) = result else {
            unreachable!("the test provider returns a value")
        };
        sha.update(bytes);
        ns
    };
    let cold = step(0);
    let now = Instant::now();
    let warm: Vec<_> = (1..=N).map(&mut step).collect();
    let elapsed_ns = now.elapsed().as_nanos();
    let live = process_memory();
    let hash: [u8; 32] = sha.finalize().into();
    if let Some(cursor) = cursor {
        assert!(cursor.is_finished());
        assert_eq!(calls, 0);
    } else {
        assert_eq!(calls, N + 1);
        let mut out = fs::File::create_new(path).expect("fresh file");
        out.write_all(&log.export().expect("complete"))
            .expect("save tape");
    }
    println!(
        r#"WLK_RESULT {{"setup_ns":{setup_ns},"cold":{cold},"warm":{warm:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{hash:?},"calls":{calls}}}"#
    );
}
