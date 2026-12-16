# Browser facade tests

These files build and test the `wasix_runtime::browser` facade in a real browser. The
architecture, deployment contract and Machine assembly are described in
[docs/architecture/browser.md](../../../../../docs/architecture/browser.md); how
to run every browser suite is in
[docs/workflows/browser-testing.md](../../../../../docs/workflows/browser-testing.md).

## Files

| File | Purpose |
| --- | --- |
| `build.sh` | builds `examples/browser-facade.rs` with `browser,wasix1` through the host recipe and assembles the runtime bundle |
| `check-features.py` | fails if the browser dependency graph gains Tokio, mio, a native VM or a compiler backend |
| `fixture-adapter.js` | `createAdapter`, the `runFixture` implementation the guest fixture runner imports |
| `io-driver.js` | the independent I/O worker: relay WebSockets and v1 HTTP `fetch` |
| `lifecycle.mjs` | real-browser lifecycle gate (see below) |
| `relay-server.mjs`, `relay-lifetime.mjs` | deterministic local WebSocket relay; repeated-connection lane |
| `example.mjs`, `baseline.mjs` | example-page regression; startup and syscall-latency measurement |
| `prepare-toolchain.sh`, `toolchain.env` | CI's pinned fixture toolchain producer |
| `*.test.mjs` | Node unit tests for the adapter, drivers, producer and asset list |

## Build and run

```sh
export CARGO_TARGET_DIR=/absolute/target-dir
export WASM_BINDGEN=/path/to/wasm-bindgen-matching-Cargo.lock
bash lib/wasix/runtime/tests/browser/build.sh
npm ci --prefix tests/wasix/browser
python3 lib/wasix/runtime/tests/browser/check-features.py
node --test lib/wasix/runtime/tests/browser/*.test.mjs
JSPI=1 node lib/wasix/runtime/tests/browser/lifecycle.mjs "$CARGO_TARGET_DIR/browser"
```

`lifecycle.mjs` covers Ctrl-C of a guest that never blocks, isolated Machines
sharing provider bytes, signal/kill/wait, output backpressure and classic-relay
guest TCP against a local WebSocket relay built on Playwright's WebSocket
server. On the current engine guests run only on the JSPI profile, so run it
with `JSPI=1`; it keeps `Atomics.waitAsync` and rejects any worker that the
coordinator did not create. An engine without JSPI reports `NOTSUP`. Set
`BROWSER=firefox` or `BROWSER=webkit` to change engines.

The fixture adapter defaults to the no-JSPI profile (`run_fixture`); passing
`jspi: true` selects `run_fixture_jspi` and keeps JSPI in workers.

## Fixture toolchain producer

CI's `fixture-export` job builds the guest toolchain from pinned sources:
`prepare-toolchain.sh` reads the LLVM, `wasixcc` and Binaryen revisions in
`toolchain.env`, builds debug tools with assertions (without bulky debug
symbols, with serialized LLVM links), and builds the EH and asyncify C
sysroots from the tracked `guest/libc` tree. It writes everything under
`WASIXV2_BROWSER_TOOLS` and an `env.sh` to source before exporting fixtures.

The cache key includes the `guest/libc` tree ID and the producer inputs. Only
executables, Clang resource headers and the two sysroots are cached, never
source checkouts or object files. A restored completion marker counts only when
every required tool and sysroot file is present. The cache is saved before
fixture export, so an export failure keeps the built tools. The cold runner
needs native build prerequisites including `lld` and `rsync` (the kernel's
`headers_install` uses `rsync` for the pinned UAPI headers).
