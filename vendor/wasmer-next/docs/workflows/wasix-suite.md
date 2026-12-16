# WASIX v2 guest suite

`tests/wasix/` builds C and C++ programs from source for `wasm32-wasixv2` with
`wasixcc` against the guest libc (libc2, in `guest/libc`) and runs them with this
checkout's `wasmer`. It is the end-to-end check that real libc programs work on the
kernel. This page covers setup and day-to-day use; the runner's full reference
(every variable, directive and exclusion rule) is
[`tests/wasix/README.md`](../../tests/wasix/README.md).

| Suite | Test names | Source |
| --- | --- | --- |
| Own fixtures | `<fixture>/<config>` | `tests/wasix/suite/` |
| musl's libc-test | `libc-test/<dir>/<test>` | `upstream/libc-test` |
| Open POSIX Test Suite | `posix/<path>` | `upstream/ltp`, `testcases/open_posix_testsuite` |
| Linux Test Project | `ltp/<runtest list>/<tag>` | `upstream/ltp`, wasix-org's fork, branch `wasixv2` |

The upstream suites are submodules under `tests/wasix/upstream/` (plus libcap and
libaio, which LTP links statically). They keep their own licenses (LTP and the Open
POSIX suite are GPLv2+). The LTP fork carries the few patches LTP needs: wasixv2
compares as newer than any kernel version, its `__linux__` checks also accept
`__wasixv2__`, and callbacks have prototypes that match their APIs.

CI does not run this suite today; run it locally before changing kernel behavior
that guests can observe.

## Rules

- New WASIX v2 program tests go in `tests/wasix/suite/`, built from source with
  `wasixcc`. Never check in prebuilt Wasm.
- v1 adapter tests and product compatibility tests do not belong here; see
  [testing.md](testing.md#wasix-v1-adapter).
- Changes that make a listed test pass must remove it from the expected-failures
  list in the same commit.

## Prerequisites

| Requirement | How to provide it |
| --- | --- |
| `wasixcc` and `wasix++` with `wasm32-wasixv2` support | on `PATH` (unreleased: wasix-org/wasixcc#87) |
| The wasix-org LLVM fork, branch `wasix-22.1.8` | `WASIXCC_LLVM_LOCATION` |
| libc2 sysroots, both configurations | `WASIXCC_SYSROOT_PREFIX=$PWD/guest/libc/build-wasixv2` |
| binaryen's `wasm-opt`, for asyncify builds | `WASIXCC_BINARYEN_LOCATION` (its install directory) |
| A host C compiler, for LTP's metadata parser | `HOSTCC` (default `cc`) |

Build the sysroots from the repository root (see
[build.md](build.md#guest-libc-sysroots)):

```bash
make -C guest/libc wasixv2-sysroot wasixv2-sysroot-asyncify
export WASIXCC_SYSROOT_PREFIX=$PWD/guest/libc/build-wasixv2
```

Use `WASIXCC_SYSROOT_PREFIX`, not `WASIXCC_SYSROOT`. The suite builds programs that
fork for the asyncify configuration, which has its own sysroot
(`sysroot-wasixv2-asyncify`); `WASIXCC_SYSROOT` names a single sysroot for every
test, so forking tests fail with it.

The guest LLVM fork is unrelated to the LLVM 23 that the engine's LLVM backend
needs.

## Running

```bash
make test-wasix                            # build wasmer (release), run everything
WASIXV2_TESTS_ARGS=ltp/ make test-wasix    # only LTP
WASIXV2_TESTS_ARGS=posix/ make test-wasix  # only the Open POSIX suite
```

`make test-wasix` (also available as `make test-wasixv2`) builds the CLI, checks
out the upstream submodules, and runs the runner against `target/release/wasmer`
by default (override with `WASIXV2_TESTS_WASMER`).
`WASIXV2_TESTS_ARGS` is passed to the runner, which takes the arguments of the
standard Rust test harness (a filter, `--exact`, `--list`, ...).

`make -C guest/libc wasixv2-test` builds both sysroots and then runs the suite
against them, with `wasmer` from `PATH` or `WASIXV2_TESTS_WASMER`.

To run the runner directly, check out the upstream suites first:

```bash
git submodule update --init --recursive --checkout -- tests/wasix/upstream
cd tests/wasix
WASIXV2_TESTS_WASMER=$PWD/../../target/release/wasmer cargo run --release -- [FILTER]
```

The first run builds LTP, which takes a few minutes per LTP commit (and again for
LTP's forking programs under asyncify). Older sysroots without Linux UAPI headers
make the first run fetch them into the build directory.

Useful runner variables (all in the README):

| Variable | Effect |
| --- | --- |
| `WASIXV2_TESTS_TIMEOUT_SECS` | baseline per-test timeout (default 60) |
| `WASIXV2_TESTS_WRAPPER` | a command every `wasmer` run goes through, e.g. `systemd-run --user --scope --quiet -p MemoryMax=4G` |
| `WASIXV2_TESTS_BUILD_DIR` | build directory (default `tests/wasix/target/suite`) |
| `WASIXV2_TESTS_USERLAND` | a directory of v2 programs mounted at `/bin`; without it, LTP shell tests are skipped |

Cap memory with `WASIXV2_TESTS_WRAPPER` on a shared machine: fork copies a
process's whole linear memory, so tests that fork hundreds of processes need many
gigabytes each.

A failure report names its cause. For a run-time failure it also lists the
syscalls the kernel answered with `ENOSYS` (from a rerun with
`RUST_LOG=wlk_trace=trace`) and the last syscalls made, which is usually where
to start. [debugging.md](debugging.md) covers the general tools.

## Tests that fork

libc2 has two build configurations, each with its own sysroot. With Wasm exception
handling (wasixcc's default) `fork` fails with `ENOSYS`; with asyncify
(`WASIXCC_WASM_EXCEPTIONS=no`) `fork` returns twice. The runner builds everything
for exception handling and rebuilds a program for asyncify when it forks:

- a fixture declares it with `//#BuildEnv: WASIXCC_WASM_EXCEPTIONS=no`;
- an upstream program is detected from its name section: it contains libc2's
  `_Fork`, libc2's `clone()` without `CLONE_VM`, or a raw `syscall(SYS_clone)` /
  `SYS_clone3`. Threads go through the internal `__clone` and do not count. Builds
  must therefore keep the name section, which they do by default.

Why fork needs asyncify, and its cost, is explained in
[execution.md](../architecture/execution.md).

## Expected failures, exclusions and flaky tests

Many tests fail until WASIX v2 is complete. A run is green when nothing regressed
and nothing started passing silently.

| File | Meaning | Effect on the run |
| --- | --- | --- |
| `expected-failures/<suite>.txt` | tests that make sense on wasixv2 and do not work yet, grouped under `## <cause>` | a listed failure is `[xfail]`; a listed pass fails the run; an unknown name fails the `expected-failures` check |
| `excluded.txt` | upstream tests that can never make sense here (block devices, real filesystems, huge pages, cgroups, kernel modules, specific CPUs), each with a `# reason`; a trailing `*` matches a prefix | not registered |
| `flaky.txt` | tests that pass or fail from run to run | reported as ignored, not run |

`<suite>` is `wasixv2`, `libc-test`, `posix` or `ltp`. LTP tests are also excluded
automatically by the requirements their metadata declares (`needs_device`,
`needs_hugetlbfs`, ...) and whole runtest lists by `EXCLUDED_LISTS`, both in
`tests/wasix/src/upstream/ltp.rs`. Tests that need root are not excluded: they
run as uid 0.

After changing `wasmer` or libc2, regenerate the lists and review the diff:

```bash
WASIXV2_TESTS_BLESS=1 make test-wasix
```

Blessing only rewrites entries for tests the run included, so a filtered run
leaves the rest of the lists alone. Commit the updated lists with the change that
caused them. For a flaky test, fix the cause and take it off `flaky.txt`.

## Fixtures

Each directory under `suite/` with a primary source is a fixture: shell scripts
(`build.sh` or any `*.sh`, each its own test), a `Cargo.toml`, `main.c`, `main.cpp`,
or `*.rs` files, in that order of precedence. Every build must produce `main`.
There is no Rust toolchain for `wasm32-wasixv2` yet, so Rust fixtures fail.

Directives configure the build and the run: `//#Directive: args` in C, C++ and Rust,
`##Directive: args` in shell scripts and `Cargo.toml`. The common ones:

| Directive | Meaning |
| --- | --- |
| `Config:{name}[:{parent}]` | start a configuration, optionally inheriting one |
| `Args:`, `Env:{k}={v}`, `Stdin:` | command line, environment, stdin |
| `ExpectedStdout:`, `ExpectedStderr:`, `ExpectedExitCode:`, `MustFail:` | expected results |
| `BuildEnv:{k}={v}` | build environment, e.g. `WASIXCC_WASM_EXCEPTIONS=no` |
| `MappedDirectory:{host}:{guest}`, `CurrentDirectory:` | passed to `wasmer run` as `--volume` and `--cwd` |
| `User:{uid}:{gid}` | passed to `wasmer run --user` |
| `Ignored:{reason}` | skip the test |

The full list is in the [README](../../tests/wasix/README.md#fixtures). The
runner does not map the build directory into the guest: a test sees only what its
directives map. Runs use `wasmer run --auto-publish=off`, so ports stay inside the
machine and tests that listen on the same port can run side by side.

## Browser runner

The suite can export an allowlisted subset of its fixtures for the browser
runner ([`tests/wasix/browser/README.md`](../../tests/wasix/browser/README.md)).
That runner cannot run guests on the current engine; see
[browser-testing.md](browser-testing.md#guest-fixtures). It never reads or
blesses the native expected-failure lists.

## Benchmarks

`tests/wasix/bench/` holds source-only benchmarks (`syscalls` and
`performance`). They are not part of the pass/fail suite, and the runner never
builds them. They need the v2 sysroots in `WASIXCC_SYSROOT_PREFIX` and a v1
wasix-libc sysroot in `WASIX1_SYSROOT_PREFIX`. What they measure and how to
compare results is in [debugging.md](debugging.md#in-repository-benchmarks).
