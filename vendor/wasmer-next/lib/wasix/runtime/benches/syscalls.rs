//! Per-call cost of syscalls through the whole stack: a hand-written guest makes one call (or a
//! fixed pair) `iters` times through `Machine::run_module`, on the default (Cranelift) engine.
//! A run's time less that of the same guest with no iterations is the time of the calls, so
//! process start and exit cancel out. Modules are compiled once per iteration count.
//!
//! ```text
//! cargo bench -p wasix-runtime --bench syscalls [-- <filter>] 2>/dev/null
//! ```
//!
//! The `stderr write` rows write to the host's stderr, hence the redirection.

use std::{
    cell::RefCell,
    collections::HashMap,
    io,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use criterion::{Criterion, SamplingMode, criterion_group, criterion_main};
use wasix_runtime::{
    ByteSink, Compile, EmptySource, Engine, Image, Loader, LocalFuture, Machine, ProcessConfig,
    Stdio,
};

/// What a loader makes of an image: the engine it runs on, and its module.
type Loaded = (Engine, wasmer::Module);

#[derive(Default)]
struct Discard;

impl ByteSink for Discard {
    fn write<'a>(&'a self, data: &'a [u8]) -> LocalFuture<'a, io::Result<usize>> {
        Box::pin(async move { Ok(data.len()) })
    }
}

/// One machine and its executor for a group of rows, with each row's modules by count.
struct Bench {
    runtime: tokio::runtime::Runtime,
    local: tokio::task::LocalSet,
    machine: Machine,
    engine: Engine,
    host_dir: PathBuf,
}

impl Bench {
    fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let local = tokio::task::LocalSet::new();
        let host_dir = std::env::temp_dir().join(format!("wasixv2-bench-{}", std::process::id()));
        std::fs::create_dir_all(&host_dir).unwrap();
        std::fs::write(host_dir.join("f"), [7u8; 4096]).unwrap();
        let machine = local.block_on(&runtime, async {
            let machine = Machine::new();
            machine
                .mount_host_dir("/host", &host_dir, true)
                .await
                .unwrap();
            machine
        });
        Self {
            runtime,
            local,
            machine,
            engine: Engine::default(),
            host_dir,
        }
    }

    fn load(&self, wat: &str) -> Loaded {
        let image = Image::copied(wat::parse_str(wat).unwrap());
        self.local
            .block_on(&self.runtime, Compile.load(&self.engine, &image))
            .unwrap()
    }

    /// Runs `loaded` once, while `sibling` (if any) yields on the same thread; its time.
    fn run(&self, loaded: &Loaded, sibling: Option<&Rc<AtomicU64>>) -> Duration {
        self.local.block_on(&self.runtime, async {
            let sibling = sibling.map(|polls| {
                let polls = polls.clone();
                tokio::task::spawn_local(async move {
                    loop {
                        polls.fetch_add(1, Ordering::Relaxed);
                        tokio::task::yield_now().await;
                    }
                })
            });
            let config = ProcessConfig {
                args: vec![],
                env: vec![],
                stdio: Stdio {
                    stdin: Arc::new(EmptySource),
                    stdout: Arc::new(Discard),
                    stderr: wasix_runtime::Stdio::inherit().stderr,
                },
            };
            let start = Instant::now();
            let (engine, module) = loaded;
            let status = self
                .machine
                .run_module(engine, module, config)
                .await
                .unwrap();
            let elapsed = start.elapsed();
            if let Some(sibling) = sibling {
                sibling.abort();
            }
            assert_eq!(status, 0, "the guest failed a check");
            elapsed
        })
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.host_dir);
    }
}

/// A row: the guest `make(n)` makes its call `n` times.
fn row(
    c: &mut Criterion,
    bench: &Bench,
    group: &str,
    name: &str,
    sibling: bool,
    make: impl Fn(u64) -> String,
) {
    let modules: RefCell<HashMap<u64, Loaded>> = RefCell::default();
    let loaded = |n: u64| {
        modules
            .borrow_mut()
            .entry(n)
            .or_insert_with(|| bench.load(&make(n)))
            .clone()
    };
    let polls = sibling.then(|| Rc::new(AtomicU64::new(0)));
    let empty = loaded(0);
    let base = (0..5)
        .map(|_| bench.run(&empty, polls.as_ref()))
        .min()
        .unwrap();
    let mut group = c.benchmark_group(group);
    group
        .sampling_mode(SamplingMode::Flat)
        .sample_size(10)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(4));
    group.bench_function(name, |b| {
        b.iter_custom(|iters| {
            let loaded = loaded(iters);
            bench.run(&loaded, polls.as_ref()).saturating_sub(base)
        })
    });
    group.finish();
    if let Some(polls) = polls {
        eprintln!(
            "{name}: the sibling task ran {} times",
            polls.load(Ordering::Relaxed)
        );
    }
}

/// v2 guest: `setup`, then `body` `n` times, then `exit_group(0)`. Scratch memory is page 0;
/// `/host/f` is at 512 and an empty path at 600.
fn v2(n: u64, shared: bool, setup: &str, body: &str) -> String {
    let memory = if shared {
        r#"(import "env" "memory" (memory 2 2 shared)) (export "memory" (memory 0))"#
    } else {
        r#"(memory (export "memory") 2)"#
    };
    format!(
        r#"(module
  (import "wasixv2" "getpid" (func $getpid (result i32)))
  (import "wasixv2" "getppid" (func $getppid (result i32)))
  (import "wasixv2" "getuid" (func $getuid (result i32)))
  (import "wasixv2" "clock_gettime64" (func $clock_gettime (param i32 i32) (result i32)))
  (import "wasixv2" "clock_getres_time64" (func $clock_getres (param i32 i32) (result i32)))
  (import "wasixv2" "clock_nanosleep_time64" (func $nanosleep (param i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "futex_time64" (func $futex (param i32 i32 i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "sched_yield" (func $sched_yield (result i32)))
  (import "wasixv2" "pipe2" (func $pipe2 (param i32 i32) (result i32)))
  (import "wasixv2" "openat" (func $openat (param i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
  (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
  (import "wasixv2" "pread64" (func $pread (param i32 i32 i32 i64) (result i32)))
  (import "wasixv2" "statx" (func $statx (param i32 i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "ppoll_time64" (func $ppoll (param i32 i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "epoll_create1" (func $epoll_create1 (param i32) (result i32)))
  (import "wasixv2" "epoll_ctl" (func $epoll_ctl (param i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "epoll_pwait" (func $epoll_pwait (param i32 i32 i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "thread_spawn" (func $thread_spawn (param i32 i32 i32 i32) (result i32)))
  (import "wasixv2" "exit_group" (func $exit (param i32)))
  (import "wasixv2" "exit" (func $exit_thread (param i32)))
  {memory}
  ;; `thread-spawn` with `clone`-style arguments, of which only the flags matter here: they go
  ;; into `clone_args` at 0xf000, with a stack below it and an empty `thread-start` at 0xf100.
  (global (export "__stack_pointer") (mut i32) (i32.const 0xe000))
  (global (export "__tls_base") (mut i32) (i32.const 0))
  (func $spawn (param $flags i32) (param i32 i32 i32 i32) (result i32)
    (i64.store (i32.const 0xf000) (i64.extend_i32_u (local.get $flags)))
    (i64.store (i32.const 0xf028) (i64.const 0xe000))
    (i64.store (i32.const 0xf030) (i64.const 0x1000))
    (call $thread_spawn (i32.const 0xf000) (i32.const 64) (i32.const 0xf100) (i32.const 8)))
  (data (i32.const 512) "/host/f\00")
  (func $check (param $r i32) (param $want i32)
    (if (i32.ne (local.get $r) (local.get $want)) (then (call $exit (i32.const 3)))))
  ;; The other end of the ping-pong: N bytes from the pipe at 0, each back to the one at 8.
  (func (export "wasixv2_thread_start") (param i32 i32) (local $i i64)
    (block $done
      (loop $next
        (br_if $done (i64.ge_u (local.get $i) (i64.load (i32.const 200))))
        (call $check (call $read (i32.load (i32.const 0)) (i32.const 48) (i32.const 1)) (i32.const 1))
        (call $check (call $write (i32.load (i32.const 12)) (i32.const 48) (i32.const 1)) (i32.const 1))
        (local.set $i (i64.add (local.get $i) (i64.const 1)))
        (br $next)))
    (call $exit_thread (i32.const 0)))
  (func (export "_start") (local $i i64)
    (i64.store (i32.const 200) (i64.const {n}))
    {setup}
    (block $done
      (loop $next
        (br_if $done (i64.ge_u (local.get $i) (i64.const {n})))
        {body}
        (local.set $i (i64.add (local.get $i) (i64.const 1)))
        (br $next)))
    (call $exit (i32.const 0))
    unreachable))"#
    )
}

/// Pipe fds at 0 and 4 (and a second pipe at 8 and 12).
const V2_PIPE: &str = "(call $check (call $pipe2 (i32.const 0) (i32.const 0)) (i32.const 0))";
const V2_PIPES: &str = "(call $check (call $pipe2 (i32.const 0) (i32.const 0)) (i32.const 0)) \
                        (call $check (call $pipe2 (i32.const 8) (i32.const 0)) (i32.const 0))";
/// `/host/f` opened read-only, its fd at 16.
const V2_HOST_FILE: &str = "(i32.store (i32.const 16) (call $openat (i32.const -100) (i32.const 512) (i32.const 0) (i32.const 0))) \
     (if (i32.lt_s (i32.load (i32.const 16)) (i32.const 0)) (then (call $exit (i32.const 2))))";

fn bench_v2(c: &mut Criterion) {
    let bench = Bench::new();
    let simple =
        |name: &str, body: &str| (name.to_string(), false, String::new(), body.to_string());
    let rows = [
        simple("empty loop", "(nop)"),
        simple("getpid", "(drop (call $getpid))"),
        simple("getppid", "(drop (call $getppid))"),
        simple("getuid", "(drop (call $getuid))"),
        simple(
            "clock_gettime64 MONOTONIC",
            "(call $check (call $clock_gettime (i32.const 1) (i32.const 64)) (i32.const 0))",
        ),
        simple(
            "clock_getres_time64 MONOTONIC",
            "(call $check (call $clock_getres (i32.const 1) (i32.const 64)) (i32.const 0))",
        ),
        // FUTEX_WAKE_PRIVATE with nobody waiting.
        simple(
            "futex FUTEX_WAKE",
            "(call $check (call $futex (i32.const 400) (i32.const 129) (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 0)) (i32.const 0))",
        ),
        (
            "memory.atomic.notify".to_string(),
            true,
            String::new(),
            "(call $check (memory.atomic.notify (i32.const 400) (i32.const 1)) (i32.const 0))"
                .to_string(),
        ),
        simple("sched_yield", "(drop (call $sched_yield))"),
        (
            "pipe write+read 1B".to_string(),
            false,
            V2_PIPE.to_string(),
            "(call $check (call $write (i32.load (i32.const 4)) (i32.const 48) (i32.const 1)) (i32.const 1)) \
             (call $check (call $read (i32.load (i32.const 0)) (i32.const 48) (i32.const 1)) (i32.const 1))"
                .to_string(),
        ),
        // statx(fd, "", AT_EMPTY_PATH, STATX_BASIC_STATS)
        (
            "statx(pipe, AT_EMPTY_PATH)".to_string(),
            false,
            V2_PIPE.to_string(),
            "(call $check (call $statx (i32.load (i32.const 0)) (i32.const 600) (i32.const 0x1000) (i32.const 0x7ff) (i32.const 1024)) (i32.const 0))"
                .to_string(),
        ),
        // One pollfd {fd, POLLIN} on the empty pipe, a zero timeout.
        (
            "ppoll(pipe) timeout 0".to_string(),
            false,
            format!(
                "{V2_PIPE} (i32.store (i32.const 64) (i32.load (i32.const 0))) (i32.store16 (i32.const 68) (i32.const 1))"
            ),
            "(call $check (call $ppoll (i32.const 64) (i32.const 1) (i32.const 80) (i32.const 0) (i32.const 8)) (i32.const 0))"
                .to_string(),
        ),
        // An epoll instance (fd at 96) watching the empty pipe for EPOLLIN; a zero timeout.
        (
            "epoll_pwait(pipe) timeout 0".to_string(),
            false,
            format!(
                "{V2_PIPE} (i32.store (i32.const 96) (call $epoll_create1 (i32.const 0))) \
                 (i32.store (i32.const 104) (i32.const 1)) \
                 (call $check (call $epoll_ctl (i32.load (i32.const 96)) (i32.const 1) (i32.load (i32.const 0)) (i32.const 104)) (i32.const 0))"
            ),
            "(call $check (call $epoll_pwait (i32.load (i32.const 96)) (i32.const 128) (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 8)) (i32.const 0))"
                .to_string(),
        ),
        (
            "host file pread 1B".to_string(),
            false,
            V2_HOST_FILE.to_string(),
            "(call $check (call $pread (i32.load (i32.const 16)) (i32.const 48) (i32.const 1) (i64.const 0)) (i32.const 1))"
                .to_string(),
        ),
        simple(
            "stderr write 1B (host stderr)",
            "(call $check (call $write (i32.const 2) (i32.const 512) (i32.const 1)) (i32.const 1))",
        ),
        // 1 ms, as a kernel timespec at 32.
        (
            "nanosleep 1ms".to_string(),
            false,
            "(i64.store (i32.const 32) (i64.const 0)) (i64.store (i32.const 40) (i64.const 1000000))"
                .to_string(),
            "(call $check (call $nanosleep (i32.const 1) (i32.const 0) (i32.const 32) (i32.const 0)) (i32.const 0))"
                .to_string(),
        ),
        (
            "pipe ping-pong between two threads".to_string(),
            true,
            format!(
                "{V2_PIPES} (if (i32.lt_s (call $spawn (i32.const 0x10f00) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)) (i32.const 0)) (then (call $exit (i32.const 2))))"
            ),
            "(call $check (call $write (i32.load (i32.const 4)) (i32.const 48) (i32.const 1)) (i32.const 1)) \
             (call $check (call $read (i32.load (i32.const 8)) (i32.const 48) (i32.const 1)) (i32.const 1))"
                .to_string(),
        ),
    ];
    for (name, shared, setup, body) in &rows {
        row(c, &bench, "v2", name, false, |n| {
            v2(n, *shared, setup, body)
        });
    }
    row(
        c,
        &bench,
        "v2",
        "getpid, sibling task on the thread",
        true,
        |n| v2(n, false, "", "(drop (call $getpid))"),
    );
}

/// v1 guest, the same shape; `proc_exit(0)` at the end. `/host/f` is at 512, relative to the
/// root preopen.
fn v1(n: u64, shared: bool, setup: &str, body: &str) -> String {
    let memory = if shared {
        r#"(import "env" "memory" (memory 2 2 shared)) (export "memory" (memory 0))"#
    } else {
        r#"(memory (export "memory") 2)"#
    };
    format!(
        r#"(module
  (import "wasi_snapshot_preview1" "clock_time_get" (func $clock_time_get (param i32 i64 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_read" (func $fd_read (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_pread" (func $fd_pread (param i32 i32 i32 i64 i32) (result i32)))
  (import "wasi_snapshot_preview1" "fd_filestat_get" (func $fd_filestat_get (param i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "path_open" (func $path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)))
  (import "wasi_snapshot_preview1" "sched_yield" (func $sched_yield (result i32)))
  (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
  (import "wasix_32v1" "proc_id" (func $proc_id (param i32) (result i32)))
  (import "wasix_32v1" "fd_pipe" (func $fd_pipe (param i32 i32) (result i32)))
  (import "wasix_32v1" "futex_wake" (func $futex_wake (param i32 i32) (result i32)))
  {memory}
  (data (i32.const 512) "host/f")
  (func $check (param $r i32) (param $want i32)
    (if (i32.ne (local.get $r) (local.get $want)) (then (call $exit (i32.const 3)))))
  (func (export "_start") (local $i i64)
    {setup}
    (block $done
      (loop $next
        (br_if $done (i64.ge_u (local.get $i) (i64.const {n})))
        {body}
        (local.set $i (i64.add (local.get $i) (i64.const 1)))
        (br $next)))
    (call $exit (i32.const 0))
    unreachable))"#
    )
}

/// `fd_pipe` at 0 and 4; iovecs {16, 1} at 128 and {32, 1} at 144; counts at 160.
const V1_PIPE: &str = "(call $check (call $fd_pipe (i32.const 0) (i32.const 4)) (i32.const 0)) \
     (i32.store (i32.const 128) (i32.const 16)) (i32.store (i32.const 132) (i32.const 1)) \
     (i32.store (i32.const 144) (i32.const 32)) (i32.store (i32.const 148) (i32.const 1))";

fn bench_v1(c: &mut Criterion) {
    let bench = Bench::new();
    let simple =
        |name: &str, body: &str| (name.to_string(), false, String::new(), body.to_string());
    let rows = [
        simple("empty loop", "(nop)"),
        simple(
            "proc_id",
            "(call $check (call $proc_id (i32.const 64)) (i32.const 0))",
        ),
        simple(
            "clock_time_get MONOTONIC",
            "(call $check (call $clock_time_get (i32.const 1) (i64.const 1) (i32.const 64)) (i32.const 0))",
        ),
        simple(
            "futex_wake",
            "(call $check (call $futex_wake (i32.const 400) (i32.const 64)) (i32.const 0))",
        ),
        (
            "memory.atomic.notify".to_string(),
            true,
            String::new(),
            "(call $check (memory.atomic.notify (i32.const 400) (i32.const 1)) (i32.const 0))"
                .to_string(),
        ),
        simple("sched_yield", "(drop (call $sched_yield))"),
        (
            "pipe fd_write+fd_read 1B".to_string(),
            false,
            V1_PIPE.to_string(),
            "(call $check (call $fd_write (i32.load (i32.const 4)) (i32.const 128) (i32.const 1) (i32.const 160)) (i32.const 0)) \
             (call $check (call $fd_read (i32.load (i32.const 0)) (i32.const 144) (i32.const 1) (i32.const 160)) (i32.const 0))"
                .to_string(),
        ),
        (
            "fd_filestat_get(pipe)".to_string(),
            false,
            V1_PIPE.to_string(),
            "(call $check (call $fd_filestat_get (i32.load (i32.const 0)) (i32.const 1024)) (i32.const 0))"
                .to_string(),
        ),
        // path_open(preopen 3, "host/f", FD_READ) to 80.
        (
            "host file fd_pread 1B".to_string(),
            false,
            format!(
                "(call $check (call $path_open (i32.const 3) (i32.const 0) (i32.const 512) (i32.const 6) (i32.const 0) (i64.const 2) (i64.const 2) (i32.const 0) (i32.const 80)) (i32.const 0)) {V1_PIPE}"
            ),
            "(call $check (call $fd_pread (i32.load (i32.const 80)) (i32.const 144) (i32.const 1) (i64.const 0) (i32.const 160)) (i32.const 0))"
                .to_string(),
        ),
    ];
    for (name, shared, setup, body) in &rows {
        row(c, &bench, "v1", name, false, |n| {
            v1(n, *shared, setup, body)
        });
    }
}

criterion_group!(benches, bench_v2, bench_v1);
criterion_main!(benches);
