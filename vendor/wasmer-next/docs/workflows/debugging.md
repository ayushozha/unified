# Debugging and profiling

This page covers how to see what the runtime is doing: logging and syscall
tracing, running the workspace CLI, inspecting and authoring Wasm, building
small C reproductions, and measuring performance against a baseline. For
building the CLI see [build.md](build.md); for the test suites see
[testing.md](testing.md) and [wasix-suite.md](wasix-suite.md).

## Logging

The CLI logs through `tracing` to stderr (`lib/cli/src/logging.rs`). Set
`RUST_LOG` with standard `EnvFilter` syntax:

```bash
RUST_LOG="warn,wlk_kernel=debug,wasmer_sdk=debug" wasmer run file.wasm
```

Target names are crate names with `-` replaced by `_`: `wlk_kernel`,
`wlk_vfs_host`, `wlk_vnet_host`, `wasix_exec`, `wasix_v1_adapter`,
`wasmer_sdk`, `wasmer_cli`, and so on. A directive matches every target that
starts with it, so `wlk=debug` covers all kernel crates and `wasix=debug` all
WASIX crates.

Without `RUST_LOG` and without `-v`, logging is off. The `-v` flags set a
global default level and raise a fixed list of targets (`wasmer`, `wasix`, `wlk`
and two legacy names) one level higher:

| Flag | Default level | `wasmer*`, `wasix*`, `wlk*` |
| --- | --- | --- |
| `-v` | warn | info |
| `-vv` | info | debug |
| `-vvv` | debug | trace |
| `-vvvv` | trace | trace |

When `RUST_LOG` is set it replaces the default level, but any `-v` still adds
its per-target directives. Use `RUST_LOG` alone when you need exact control.
`--log-format json` emits machine-readable lines, and `--log-events new|close|all`
selects which span events are logged.

### Tracing every syscall

Every machine's syscall stack includes the `Trace` layer
(`wlk/crates/trace/src/lib.rs`, wired in `lib/wasix/runtime/src/lib.rs` as
`MachineSyscalls`). It emits one `trace` event per completed syscall, with the
task id, the decoded `Syscall` and its result:

```bash
RUST_LOG="wlk_trace=trace" wasmer run file.wasm 2> syscalls.log
```

`-vvv` and above also turn this on, because `wlk` is a prefix of `wlk_trace`;
expect very large output.

Things to know when reading the trace:

- It shows kernel syscalls, not guest imports. A WASIX v1 or WASI preview1
  import is translated by the v1 adapter and can turn into several kernel
  calls or none, so v1 import counts and v2 syscall counts have different
  denominators.
- Pointer arguments are guest addresses. Paths, `timespec` values and buffers
  are not decoded, so a `Statx` cannot be attributed to a file name from the
  trace alone.
- Tracing perturbs timing. Keep traced runs separate from timed runs.

### tokio-console

`make build-wasmer-debug` builds a debug CLI with `RUSTFLAGS="--cfg
tokio_unstable"` and the `tokio-subscriber` feature, which registers
`console-subscriber` next to the log layer. Run the binary, then attach
`tokio-console` to inspect tasks and wakeups on the host runtime.

## Running the workspace CLI

Run the CLI from source without installing it:

```bash
cargo run -p wasmer-cli --features cranelift -- run file.wasm
```

Select a compiler backend feature on `wasmer-cli` itself
(see [build.md](build.md#building-the-cli)).

Useful run options while debugging (`wasmer run --help` is authoritative):

| Option | Use |
| --- | --- |
| `--cranelift`, `--llvm`, `--singlepass`, `--v8` | Pick the backend explicitly instead of the first one built in |
| `--disable-cache` | Compile every module fresh instead of using the module cache |
| `--compiler-debug-dir DIR` | Write compiler IR and objects to `DIR`; also disables the module cache |
| `--profiler perfmap\|gdb\|lldb` | Emit symbol information for JIT code (see [Profiling](#profiling-with-perf)) |
| `--compiler-threads N` | Bound compilation parallelism |
| `--stack-size BYTES` | Set the engine's guest stack size |
| `--no-tty` | Keep stdio as plain streams even on a terminal |
| `--no-init` | Run the program as pid 1 instead of under the built-in init |
| `--user UID[:GID]` | Run as another guest user; the default is 1:1 |
| `--offline`, `--use PATH` | Resolve packages only from local `.webc` files and local registries |

Notes:

- Options the WASIX v2 machine cannot honour are rejected with "the WASIX v2
  kernel does not support ... yet": `--enable-async-threads`,
  `--enable-cpu-backoff`, `--coredump-on-trap`, `--entrypoint` for a plain
  module, and `--invoke` other than `_start`
  (`reject_options_unsupported_by_the_machine` in
  `lib/cli/src/commands/run/machine.rs`).
- Guest listeners are published on the host automatically
  (`--auto-publish`, default `same`). Use `--auto-publish off` with explicit
  `--publish HOST_PORT:GUEST_PORT` when you need a fixed mapping. Plain `--net`
  changes nothing for outgoing connections.
- `wasmer --version -v` prints the build's commit hash, host triple, CPU
  features and compiled-in backends. Record it with every result; release
  builds of different revisions report the same package version.
- The module cache lives under `$WASMER_CACHE_DIR/cache-v1/compiled/`
  (`lib/sdk/native/src/client.rs`). `wasmer cache dir` prints the cache root.
- A guest that computes without making syscalls takes no signal until its
  next syscall, but a fatal one, which the engine's interrupt delivers. Without a console (`--no-tty`, or stdin not a terminal), the
  third unanswered `Ctrl+C` in a row makes `wasmer run` exit; on a console
  `^C` goes to the guest's terminal, so kill the host process. See
  [execution.md](../architecture/execution.md#busy-guests) for the
  interruption model.

## Inspecting and authoring Wasm

- Inspect a module with `wasm-tools print file.wasm`. The output is large;
  pipe it through `grep` or `head`. `wasm-tools print file.wasm | grep
  '(import'` answers most "unknown import" failures: it shows which ABI
  (`wasixv2`, `wasix_32v1`, `wasi_snapshot_preview1`, an extension namespace)
  the module expects.
- Author test cases in WAT and assemble them with
  `wasm-tools parse file.wat -o file.wasm`. `wasmer run` also accepts `.wat`
  directly.
- Reduce hard cases with `wasm-opt` (binaryen) and `creduce`.
- Look for a `dylink.0` custom section to tell a dynamically linked main or
  side module from a static one.

## Compiling a C reproduction

A small C program is usually the fastest way to isolate a runtime bug. Build
it with `wasixcc` for the ABI you are debugging.

For WASIX v2, select the target and libc2's sysroots (built as described in
[wasix-suite.md](wasix-suite.md)):

```bash
WASIXCC_TARGET=wasm32-wasixv2 \
WASIXCC_SYSROOT_PREFIX="$PWD/guest/libc/build-wasixv2" \
  wasixcc -g -O0 repro.c -o repro.wasm
```

Programs that `fork` need the asyncify configuration:
add `WASIXCC_WASM_EXCEPTIONS=no` (this also needs binaryen's `wasm-opt`).

For WASIX v1, with the v1 `wasixcc` and sysroot:

```bash
WASIXCC_WASM_EXCEPTIONS=1 WASIXCC_PIC=1 wasixcc -g -O0 repro.c -o repro.wasm
```

Once the repro shows the bug, turn it into a test next to its siblings: v2
programs in `tests/wasix/suite/`, v1 adapter fixtures in
`lib/wasix/v1-adapter/tests/wasm_tests/` (see [testing.md](testing.md)). Prebuilt
Wasm is never checked in.

### Differential debugging

When behaviour differs from another runtime (native Linux, the released Wasmer
CLI, or an older build of this repository), run the *same* guest bytes on both
and compare one precise observable: an errno, an exit status, a deadline, or
the time at which a signal handler runs. Make the repro print that observable.
This separates the runtime from the application and usually points straight at
one syscall.

## Measuring performance

Most wrong conclusions about performance come from comparing unlike things.
The rules below apply to micro-benchmarks and to whole applications alike.

### Pin everything

- Run the same Wasm or `.webc` bytes on both sides and record their SHA-256.
- Use the same backend on both sides (`--cranelift`) and record
  `wasmer --version -v` and the binary's SHA-256 for each.
- Use release builds. Build with `WASMER_REPRODUCIBLE_BUILD=1` if you want
  the build date out of `--version -v`.
- Pin registry packages exactly with `name@=version`. `name@version` is a
  semver requirement and can resolve to a newer release.
- Give each side its own `WASMER_DIR` and `WASMER_CACHE_DIR`, and warm the
  module cache before timing so that compilation and startup stay outside the
  measured window.

### Control the machine

- Pin the runtime, any database and the load client to disjoint CPUs with
  `taskset`, and run at a stable priority.
- Check that no `cargo`, `rustc` or other heavy process runs before and after
  each measurement; record the load average. Discard results that overlap with
  other work.
- Interleave the two sides (AB, BA, AB, ...) instead of running all of A, then
  all of B, so that drift hits both alike. One pair of numbers is provisional;
  repeat. Never compare against numbers from an earlier session; rerun both
  sides in the same window.

### Measure the right quantity

- **CPU per unit of work.** For a server, measure process CPU over a fixed
  load window and divide by completed responses. Also measure the CPU rate of
  the warmed server while idle and subtract it ("idle-adjusted CPU"). The v2
  runtime is not silent when idle: a CPU-accounting sampler thread
  (`wasixv2-cpu`, `lib/wasix/exec/src/cputime.rs`) wakes every millisecond
  while any guest instance is registered.
  Report gross and idle-adjusted numbers.
- **Per-thread CPU.** `pidstat -t -p PID 1` splits CPU by thread. Guest
  threads beyond the first are named `wasixv2-guest`; the CLI runs the initial
  guest on its main thread. The host network reactor is `wlk-vnet-host`
  and the DNS resolver `wlk-vnet-resolver`. A thread's run-queue wait is
  the second field (nanoseconds) of `/proc/PID/task/TID/schedstat`. If almost all CPU sits in
  guest threads with little runnable wait, the cost is request-scoped work in
  guest code or in syscalls made from it, not I/O waiting.
- **Application-level counters first.** Before profiling, compare what the
  application itself reports on both sides: cache hit and miss counts,
  compiled-script counts, query counts. A semantic difference (for example a
  file timestamp that makes a timestamp-validating cache recompile on every
  request) shows up there immediately and can dwarf any per-syscall cost.
- **Fixed-work loops with slopes.** For a cost per operation, run the same
  guest with two iteration counts in separate processes and subtract
  (high minus low), so startup and teardown cancel. Have the guest check a
  result so the work cannot be optimised away.
- **Syscall counts are not host syscall counts.** One guest import can map to
  zero or several kernel calls, and one kernel call to zero or several host
  syscalls. Host `strace` also sees the runtime's background threads. Compare
  counts only within the same visibility layer.

### In-repository benchmarks

For the cost of one syscall through the whole native stack without a guest
toolchain, the `wasix-runtime` crate has a Criterion benchmark
(`lib/wasix/runtime/benches/syscalls.rs`). Hand-written guests make one call
`iters` times through `Machine::run_module`; the time of the same guest with
zero iterations is subtracted:

```bash
cargo bench -p wasix-runtime --bench syscalls -- <filter> 2>/dev/null
```

Two source-only guest harnesses live outside the pass/fail suite:

- [`tests/wasix/bench/syscalls`](../../tests/wasix/bench/syscalls/README.md):
  `sysbench.c` times the syscall hot path (getpid, read, write,
  `clock_gettime`, dup/close, path stat and open on tmpfs and on a host
  volume, thread and spawn). It builds for both v2 and v1. `run.sh` runs one
  binary on both ABIs; `ab.sh` interleaves two `wasmer` binaries on one call
  type and prints medians.
- [`tests/wasix/bench/performance`](../../tests/wasix/bench/performance/README.md):
  `micro.c` builds unchanged for native Linux, WASIX v1 and WASIX v2 and
  covers pipes, files, TCP, fork/exec, threads, futex, poll/epoll and mmap.
  `run.py` alternates configurations, warms modules and reports internal
  nanoseconds per operation.

A v1-built program run on this CLI measures the v1 ABI on the v2 kernel, not
the legacy v1 runtime; label comparisons accordingly.

For whole applications, `tests/integration/real-packages` runs registry
packages (Bash, PHP, PHPix, static-web-server, WordPress) through the CLI; see its
[README](../../tests/integration/real-packages/README.md). `make
test-real-packages` is a functional smoke test with a debug build. For a load
target, run one server with a release binary, for example
`WASMER_BIN=$PWD/target/release/wasmer bash tests/integration/real-packages/run.sh wordpress`;
server subcommands keep serving after their checks.

### Profiling with perf

Release builds keep native symbols. For DWARF call graphs build the
`release-debug` profile:

```bash
cargo build --profile release-debug -p wasmer-cli --features cranelift --bin wasmer
```

JIT-compiled guest code has no symbols unless you ask for them.
`--profiler perfmap` makes the engine append one line per compiled function
to `/tmp/perf-<pid>.map`, which `perf report` picks up. Functions are named
from the module's name section, so build the guest with names (`-g`, or do not
strip them). The map is written whenever the engine loads an artifact,
including from the module cache. The second column of each line is the
function's code size in hex, so diffing the maps of two builds by name compares
generated code size per function.

```bash
wasmer run --cranelift --profiler perfmap app.wasm &
perf record -F 499 -e cpu-clock:u --call-graph dwarf -p $! -- sleep 30
perf report
```

- `perf_event_paranoid` above 2 blocks unprivileged sampling; run only
  `perf record` with elevated privileges, not the runtime. Pass `-f` to
  `perf report` when the map or data file belongs to another user.
- Guest frames often end the unwound stack, so caller chains through guest
  code are incomplete. Attribute by leaf symbol: guest JIT code, the syscall
  dispatch and import path, filesystem, allocator, and the rest.
- Check coverage: the sampled CPU should account for most of the process CPU
  in the window. A sampler that misses runtime threads or JIT code gives
  misleading percentages (GNU gprofng, for one, records only a small fraction
  of v2 samples).
- `perf stat -e instructions:u,cycles:u,branches:u,branch-misses:u` on a
  fixed-work loop separates "more instructions" (code generation) from
  "slower instructions" (cache and branch behaviour).

`--profiler gdb` and `--profiler lldb` instead write a debugger command file
(`/tmp/wasmer-gdb.<pid>` or `/tmp/wasmer-lldb.<pid>`) and print the command
that loads it. They register only modules loaded from the module cache, so run
the program once to fill the cache and never use `--disable-cache` with them.
