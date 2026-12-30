# Wasmer World for Rust

Use the local `wasmer-world` crate to run small WebAssembly environments
with checkpoints. To run packages with directories, networking or WASIX
commands, use the sibling [native SDK](../native/README.md).

```rust
use wasmer_world::{Error, Value, World};

fn main() -> Result<(), Error> {
    let source = r#"(module
        (memory (export "memory") 1 2)
        (func (export "add") (param i32) (result i32)
            (i32.store (i32.const 0)
                (i32.add (i32.load (i32.const 0)) (local.get 0)))
            (i32.load (i32.const 0))))"#;
    let program = World::builder(source).pages(2).fuel(1000).compile()?;
    let mut first = program.create();
    let empty = first.snapshot();
    first.call("add", &[Value::I32(7)])?;
    let mut branch = first.fork();
    let value = branch.call("add", &[Value::I32(3)])?;
    assert_eq!(&*value, &[Value::I32(10)]);
    assert_eq!(&first.snapshot().memory()[..4], &7_i32.to_le_bytes());
    first.rewind(&empty)?;
    assert_eq!(&first.snapshot().memory()[..4], &[0; 4]);
    Ok(())
}
```

One program can create many independent worlds. Each worker thread keeps
one warm execution store. Switching programs replaces that store. A worker
that stays idle can retain the most recent store until it switches programs
or exits. Move worlds and snapshots across workers as needed.

A successful call commits memory and mutable globals together. A trap, a
missing export, a type mismatch or fuel exhaustion preserves the last
checkpoint. Rewind accepts snapshots from any branch of the same compiled
program. A snapshot keeps its program and memory alive.

The current contract accepts binary or text modules with one exported
private memory, numeric calls and no imports, tables, passive segments
or start function. The page limit caps memory growth. Native fuel counts guest
work deterministically without adding guest globals. Set a positive fuel
limit up to the maximum signed 64-bit integer. Treat compilation inputs as
trusted. Runtime limits do not cover compilation.

Use `World::builder(source).timeout(std::time::Duration::from_millis(50))`
or `Program::with_config(source, WorldConfig { limits, timeout })` for an
optional per-call wall deadline on Unix. Each timed worker has one timer
thread. Use fuel for consistent scoring. A busy host can hit a deadline
sooner in guest instructions. Late results leave the last committed image
intact and consume the full granted budget. The fixed timeout excludes
queueing and checkpoint creation.

For requests with a specific deadline, compute a monotonic
`std::time::Instant` before dispatch and call
`world.call_until(name, args, deadline)` on a timed program. The earlier
of the request deadline and the configured timeout ends guest execution.
A stale request is refused without charging it. A shared budget that is
already in use returns an I/O error of kind `WouldBlock`. Retrying requires
the original deadline. Late results are discarded even if time ran out
while capturing the new checkpoint. The caller can still return late
because guest polls, the operating system and checkpoint capture take time.

Native metering changes the checkpoint identity. Older files created with
middleware globals are incompatible and will be rejected. Keep the matching
older runtime to read those files.

Run `cargo +nightly test --locked -p wasmer-world` from the Wasmer workspace.

Use `world.save(path)?` and `world.restore(path)?` for local disk recovery.
Only restore trusted files made with the same source bytes, execution
limits, architecture and compatible engine. A file contains the state of
the guest in compressed form, without encryption or a producer signature.
Saving atomically replaces the destination after syncing the new file.
A failed restore preserves all state of the running world.

## Image and audio observations

A guest can return the address of an [observation frame](../../../wlk/crates/observation-frames/README.md)
as its integer observation. Read it in place with
`Frame::read(snapshot.memory(), step.observation as u32)`. After a batch,
`pool.snapshots()` returns one handle per lane in input order.

## Pause an idle branch

Use `suspend` at a turn boundary to move one branch into a private temporary
file. A successful transfer consumes the old owner. On error, recover the
unchanged owner in `failure.state` and inspect `failure.error`. A retry can
use another directory or the same handle after fixing a read error.

```rust
use wasmer_world::{SuspendedWorld, TransitionError, World};
use std::path::Path;

fn pause(world: World, private_dir: &Path) -> Result<SuspendedWorld, TransitionError<World>> {
    world.suspend(private_dir)
}

fn wake(idle: SuspendedWorld) -> Result<World, TransitionError<SuspendedWorld>> {
    idle.resume()
}
```

The directory must be private, trusted and stable for the handle's lifetime.
The archive is compressed and unencrypted. The handle owns its path and
expected digest and closes the file descriptor while idle. Resuming checks
the archive before applying any state. A successful resume or dropping the
handle removes the file on a best-effort basis. A process crash can leave
files behind. Use `save` and `restore` for restart recovery.

A suspended handle keeps the program and any attached host budget. Siblings
can continue to spend that budget. The handle releases the branch's committed
image. Other snapshots, shared program memory, per-thread executors and the
operating system's file cache can remain resident. Resuming reads the entire
bounded archive. To reproduce the memory and wake measurements, run
`python3 benchmarks/wlk/suspend_world.py` from the repository root on macOS.

## Limit concurrent batches

Use one `PoolAdmission` value across all cooperating pools. Each construction,
step or reset reserves the whole batch before creating any branches. The
limit counts queued and running lanes, including lanes that are skipped by
a partial reset. Idle pools keep their snapshots and release their slots.
`Pool::new` remains available without an admission policy.

```rust
use wasmer_world::{Error, Pool, PoolAdmission, World};

fn start(world: &World, lane_limit: usize, memory_limit: u64) -> Result<Pool, Error> {
    let shared = PoolAdmission::new(lane_limit, Some(memory_limit))?;
    Pool::with_admission(world, lane_limit, None, shared)
}
```

Pass `shared.clone()` to share the limit with another pool. An overloaded
pool returns `Error::Io` with `std::io::ErrorKind::WouldBlock`. Defer the
whole batch or reduce new demand. A rejection leaves the world state,
call count and instruction allowance unchanged. An admitted guest that
traps still spends its execution budget.

The optional byte threshold checks current process memory before staging.
On macOS the larger of RSS and physical footprint must be below the
limit. Linux uses the approximate `VmRSS` reading from
[`/proc/self/status`](https://man7.org/linux/man-pages/man5/proc_pid_status.5.html).
A missing or invalid sample returns an error. Other platforms support
the lane limit alone. Leave enough room for the new batch and other
processes. The limit cannot prevent allocations after the sample or
guarantee host memory availability.

## Set worker placement

`Pool::with_placement` takes one request per persistent thread. It checks
each request in that worker before the pool accepts work. The optional
admission policy still limits the entire batch. Default constructors
inherit host scheduling as before.

```rust
use wasmer_world::{Error, Pool, PoolAdmission, WorkerPlacement, World};

fn place(world: &World, request: WorkerPlacement) -> Result<Pool, Error> {
    let guard = PoolAdmission::new(16, None)?;
    Pool::with_placement(world, 16, &[request], Some(guard))
}
```

On Linux use `WorkerPlacement::allowed_cpus()?` to inspect the calling
thread's mask, then choose distinct `WorkerPlacement::Cpu(id)` values
from it. A container time quota can limit the worker count even when more
CPU IDs are visible. Other jobs can still run on the same processors.

macOS accepts `WorkerPlacement::UserInitiated` for interactive requests
and `WorkerPlacement::Utility` for longer work. These classes guide the
scheduler. They do not bind a thread to a specific processor. An
unsupported request returns `Error::Unsupported`. The host can change
its scheduling policy after initialization.

## Admit urgent steps first

Give cooperating pools a shared `PoolAdmission::with_priority` guard.
Use the queued method on the calling thread. Its deadline covers admission,
including the memory check. After admission, the configured guest fuel and
execution deadlines still apply. A running batch finishes before another
batch can use its lanes.

```rust
use std::time::{Duration, Instant};
use wasmer_world::{BatchPriority, Error, Pool, PoolAdmission, World};

fn run(world: &World) -> Result<(), Error> {
    let policy = PoolAdmission::with_priority(8, None, 32, 3)?;
    let mut urgent = Pool::with_admission(world, 8, None, policy.clone())?;
    let admit_by = Instant::now() + Duration::from_millis(20);
    let _results = urgent.step_batch_queued(&[1; 8], BatchPriority::Urgent, admit_by)?;
    Ok(())
}
```

This example allows eight admitted lanes and 32 waiting batches. Up to
three urgent batches can pass a waiting normal batch. Each class keeps
arrival order. The next eligible batch waits for all its lanes, which can
leave some lanes idle while a larger request waits. `waiting()` counts
blocked callers. `outstanding()` counts admitted lanes.

Full queues, oversized claims and memory pressure return
`Error::Io(WouldBlock)`. An expired wait returns `Error::Io(TimedOut)`.
Neither consumes guest budget. The immediate methods still return without
queueing and cannot pass an existing waiter. A queued step requires a
priority guard. Use a separate caller per concurrent pool.

## Sign a rollout

Enable the `receipts` feature to sign rollouts. `Program::rollout` records an
episode from its seeded reset and `Receipt::sign` returns a DSSE envelope over
the module digest, limits, seed, a hash chain of every step, fuel, reward and
final state. A third party can check the signature with `receipt::verify`, the
steps with `receipt::verify_transcript`, or everything with
`Program::verify_receipt`, which runs the episode again. Only the last one shows
that the reward is true. Supply your own Ed25519 key. Assign the seed yourself
if the signer could otherwise pick the best of many. Imports from the host are
unsupported, so receipts cover self-contained environments only.

## Continuous episode events

Feed a single ordered episode from one or more producers. Share the queue
through a reference or Arc. When push returns an error, the returned event
was never accepted. Retry it later or tell the sender to slow down. Use one
consumer per ordered episode. A second consumer can finish a later event
first. The caller owns the identifiers and must correlate retries.

```rust
use wasmer_world::{Command, Error, Event, EventQueue, Outcome, World};

fn process(world: &mut World) -> Result<(), Error> {
    let events = EventQueue::new(64)?;
    let reset = Event { id: 1, command: Command::Reset(7) };
    if let Err(pending) = events.push(reset) {
        // Preserve this event for a later attempt.
        return Err(Error::State(format!("queue full for {}", pending.id)));
    }
    if let Some((id, outcome)) = events.process_next(world) {
        assert_eq!(id, 1);
        let Outcome::Reset(observation) = outcome? else { unreachable!() };
        println!("initial observation {observation}");
    }
    Ok(())
}
```

Every accepted operation leaves the queue at most once. A failure consumes
that event and leaves the guest at the last successful transition. The queue
is volatile host state and stays outside world snapshots. Consumers can use
pop to take ownership without executing an event. Choose a capacity up to
MAX_BATCH_SIZE. Allocation happens once at construction. The transport test
measures delivery on two busy threads separately from guest execution.

## Timing an event

Capture arrival once, before the first attempt to submit. On a full queue
retry the returned TimedEvent unchanged. A completion carries its identifier
and all three timestamps, even for a failed transaction.

```rust
use wasmer_world::{Command, Error, Event, EventQueue, World};

fn observe(world: &mut World) -> Result<(), Error> {
    let queue = EventQueue::timed(32)?;
    let event = Event { id: 3, command: Command::Step(1) }.timestamp();
    queue.push(event).map_err(|_| Error::State("queue full".into()))?;
    if let Some(reply) = queue.process_next(world) {
        let span = reply.timing;
        assert_eq!(span.wait_ns() + span.service_ns(), span.elapsed_ns());
        println!("event {} took {} ns", reply.id, span.elapsed_ns());
        reply.result?;
    }
    Ok(())
}
```

Read arrival_ns, start_ns and finish_ns relative to one process-local
monotonic epoch. These are elapsed nanoseconds. Consecutive readings can
tie, and the units do not specify hardware resolution. Values saturate at
u64::MAX. Never compare these values across processes or interpret them
as dates. Ordinary events do not contain timestamps or read this clock.

## Borrowed episode frames

Program::verify_parity_frames takes an immutable byte slice and an optional
expected episode count. It produces the same report as verify_parity for
JSON lines. Each record starts with a 20-byte header and contains at least
one fixed 17-byte step. Concatenate records without alignment or separators.
Use little-endian integers and IEEE 754 binary64 rewards throughout.

| Header offset | Size | Meaning |
| --- | ---: | --- |
| 0 | 4 | ASCII WPR1 |
| 4 | 4 | Unsigned step count |
| 8 | 8 | Unsigned reset seed |
| 16 | 4 | Signed initial observation |

| Step offset | Size | Meaning |
| --- | ---: | --- |
| 0 | 4 | Signed action |
| 4 | 4 | Signed expected observation |
| 8 | 8 | Finite expected reward |
| 16 | 1 | Bit 0 for terminated, bit 1 for truncated. All other bits must be zero. |

Every episode including its header must fit in MAX_EPISODE_BYTES. The verifier
borrows the original storage and decodes scalars without constructing a list
of steps. It checks the entire frame format before executing that episode,
including steps after an expected mismatch. A malformed stream returns an
error. A valid stream with a divergence returns the first mismatch and counts
one failure per affected episode. Use the JSON line reader for streaming files.

## Shared messages between Stores

SharedRing reserves one 64 KiB shared WebAssembly page. Choose a capacity
of 2 through 2048, inclusive, and use a power of two. Each message contains
an opaque 64-bit ID and a 64-bit payload. Only a private transport instance
sees the underlying page. For each participating Store on the same engine,
attach a RingPort once and reuse it. The channel is external to individual
worlds. The import restrictions on transactional World calls still apply.

```rust
use wasmer::{Engine, Store, sys::{Cranelift, EngineBuilder}};
use wasmer_world::{Error, Message, SharedRing};

fn send() -> Result<(), Error> {
    let engine: Engine = EngineBuilder::new(Cranelift::default()).into();
    let mut writer = Store::new(engine.clone());
    let mut reader = Store::new(engine);
    let queue = SharedRing::new(&mut writer, 64)?;
    let tx = queue.attach(&mut writer)?;
    let rx = queue.attach(&mut reader)?;
    let msg = Message { id: 7, data: 42 };
    assert!(tx.try_push(&mut writer, msg)?);
    assert_eq!(rx.try_pop(&mut reader)?, Some(msg));
    Ok(())
}
```

Grant a guest only the capabilities it needs. Import sender() as
`(param i64 i64) (result i32)` and receiver() as `(result i32 i64 i64)`.
Success returns 1. On a failed read the two payload words are zero.
A failed push leaves the item with the caller. Never treat a failed call
as confirmation that the channel is permanently empty or closed.

Multiple producers and consumers can attach to the same page. Each call
attempts one atomic reservation. The caller chooses whether to retry on
contention, retry later, or report backpressure. A producer can have a
reserved position while another finishes. A stalled publisher can delay
delivery at the head. Use a trusted transport that cannot be interrupted
after reservation. If transport execution traps, discard the affected
queue. Use a separate ring per trust domain. Messages and cursors are
volatile and outside the scope of guest checkpointing.

## Two-way byte streams

DuplexStream::pair creates a nonblocking host stream and two imports for
one guest. Each direction uses a separate fixed queue. Choose a power of
two from 2 through 2048 as the number of **words** per direction. The two
backing pages occupy 128 KiB in total, before compiled code and Store costs.

- Import unified_stream.send with two i64 arguments for length and payload.
  A result of 1 means accepted. On 0 retain the word and try again later.
- Import unified_stream.receive with no arguments and results i32, i64 and
  i64. A leading 1 means a word follows. A leading 0 means no word is ready.
- Use length 1 through 8 and pack bytes into the low end of a little-endian
  word. All unused bytes must be zero. Length and payload both zero close
  that direction after earlier messages. A malformed word faults the stream.

The host uses std::io::Read and Write. A call transfers up to eight bytes.
Keep an offset across partial operations. WouldBlock indicates no progress
and is different from a read of zero on a nonempty buffer, which means the
guest ended its stream. A successful write immediately publishes one word.
Use close_write and retry on WouldBlock until the end marker is sent. The
other direction remains readable. Dropping an endpoint does not enqueue
a marker. Manage receiver lifetimes and host deadlines explicitly.

Pass the returned imports to a trusted guest module in the original Store.
For untrusted guest code the host must impose execution limits and discard
the channel if a transport call traps after reservation. The example guest
in src/stream/tests.rs retains a pending reply under backpressure. Neither
channel is rolled back with a world snapshot.

## Save episode turns automatically

Give one episode a private checkpoint path and a positive interval. Save every Nth successful turn and the final turn, even if it ends early. To save immediately before calling a host tool, use `flush`. The tool call itself remains the host's responsibility.

```rust
# use wasmer_world::{World, Error};
# fn run(world: &mut World, path: &std::path::Path) -> Result<(), Error> {
let mut episode = world.checkpoint_every(16, path)?;
let result = episode.step(1)?;
if !result.terminated && !result.truncated {
    episode.flush()?;
}
# Ok(())
# }
```

A failed required write leaves the world at its previous step. Guest work still counts against the shared budget. The handle borrows the world exclusively. Once it goes out of scope, ordinary steps have no automatic writes. Restore the saved file with `World::restore` and attach the interval again to continue from its stored turn. Use the original host budget when resuming.

The path belongs to a single writer in a trusted directory. The last successful file replaces the previous one. A flush leaves the periodic schedule unchanged. A crash can lose turns since the last save. This mechanism cannot guarantee recovery after power loss or make an external action safe to repeat.

## Recover a worker process

`World::supervise` reads a trusted branch checkpoint, starts a worker and restores
the last committed turn after each exit. The checkpoint is authoritative even on
the first call. Use `world.save_new(&path)?` once to start a new episode. The
worker creates the same program with the same limits, restores this path and
uses `checkpoint_every` to save progress. Its exit is successful only if the
checkpoint is terminal or truncated. A final save followed by a crash is complete.

```rust,no_run
# use wasmer_world::{World, Error};
# use std::{path::Path, process::Command, time::Duration};
# fn run(world: &mut World, path: &Path, executable: &Path) -> Result<(), Error> {
let restarts = world.supervise(path, 2, Duration::from_secs(30), |file, _attempt| {
    let mut child = Command::new(executable);
    child.env_clear().arg(file);
    child
})?;
assert!(world.episode().1);
assert!(restarts <= 2);
# Ok(())
# }
```

The host selects the executable and controls its environment. Use a trusted,
non-daemonizing process without piped output. The per-attempt timeout starts
after spawn. The supervisor terminates and waits for a timed-out child before
reading the checkpoint. An abnormal exit or timeout may trigger a retry. A
missing file, invalid restore, rollback, changed state at the same turn, launch
error or successful exit without a final checkpoint stops recovery. A valid
checkpoint remains available in memory after retries run out.

Use a private directory, a unique file per episode and a filesystem that supports
advisory locks. Keep the sibling `.lock` file in place. The lock covers all attempts
and only coordinates cooperating supervisors. It does not protect against a
writer using a different path or a surviving child after supervisor loss.
Subprocesses cannot share an in-process spending ledger, so the API rejects
worlds with a budget attached. Unsaved work can run again. External effects
require their own protection against duplicate operations.

Run `python3 benchmarks/wlk/worker_recovery.py` on macOS to compare clean worker
exits with one restart after the first unsaved turn.
