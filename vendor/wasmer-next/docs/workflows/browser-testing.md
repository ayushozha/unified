# Browser testing

This page covers how to build the threaded browser runtime and run the browser
test suites. For what the runtime is and how it fits together, see
[browser.md](../architecture/browser.md). The `@wasmer/sdk` browser tests are
separate; see [`lib/sdk/js/README.md`](../../lib/sdk/js/README.md).

## The suites

| Suite | Where | What it checks | CI |
| --- | --- | --- | --- |
| wasm compile checks | `make check-wasixv2-wasm` | each browser feature set compiles for `wasm32-unknown-unknown` | `test.yaml` |
| WLK wasm and protocol checks | `wlk/`, see below | host `browser` feature and web drivers compile; coordinator protocol unit tests | `wlk.yml` |
| driver crate tests | `wlk/crates/{stdio,vfs,vnet}-web/tests` | drivers on native; the Web Streams adapter under Node | Rust tests in `wlk.yml` |
| host runtime smoke | `wlk/crates/host/tests/browser/` | worker bootstrap, TLS cleanup, admission, timers; no guest kernel | `wasixv2-browser.yaml` (`runtime`) |
| facade tests | `lib/wasix/runtime/tests/browser/` | dependency audit, JS unit tests, and `lifecycle.mjs` in a real browser | `wasixv2-browser.yaml` (`runtime`) |
| foreign memory | `lib/wasix/exec/tests/browser/` | the memory-copy service | no |
| fixture runner | `tests/wasix/browser/` | source-built guest fixtures in a real browser | runner unit tests and transport smoke only (`adapter`) |

Browser tests that execute guest code build their runtime and guests from source.
Never commit
generated Wasm or runtime assets, and give each run a new artifact directory so
results from an earlier run cannot pass for a new one. A missing required
browser capability fails the run; there are no browser expected-failure lists.

## Prerequisites

- Node.js 22 or newer.
- The pinned Playwright and its browsers: `npm ci` and
  `npx playwright install --with-deps chromium` in `tests/wasix/browser`. Add
  `firefox webkit` for the other engines. The facade tests import Playwright
  from that directory too.
- The nightly pinned in `wlk/crates/host/tests/browser/build.sh`, with
  `rust-src` and the wasm target. It is installed alongside, not as the
  default:

  ```sh
  rustup toolchain install nightly-2026-08-08 --profile minimal \
    --component rust-src --target wasm32-unknown-unknown
  ```

- A `wasm-bindgen` CLI whose version equals `wasm-bindgen` in `Cargo.lock`.
  Put it on `PATH` or point `WASM_BINDGEN` at it.

## Building the runtime

```sh
export CARGO_TARGET_DIR="$PWD/target/browser-facade"
bash lib/wasix/runtime/tests/browser/build.sh
```

This builds `lib/wasix/runtime/examples/browser-facade.rs` with
`browser,wasix1`, runs `wasm-bindgen`, inspects the artifact and assembles the
whole bundle in `$CARGO_TARGET_DIR/browser`. Without `CARGO_TARGET_DIR` it
uses `target/b8-browser` in the repository.

The scripts read these variables:

| Variable | Meaning |
| --- | --- |
| `CARGO_TARGET_DIR` | build directory; the bundle lands in its `browser/` |
| `WASM_BINDGEN` | the `wasm-bindgen` CLI (default: `wasm-bindgen` on `PATH`) |
| `WASIX_BROWSER_CPUS` | CPU list for `taskset` (default `4-7`; CI uses `0-3`) |
| `WASIX_BROWSER_WORKSPACE`, `_PACKAGE`, `_EXAMPLE`, `_FEATURES` | what the host `build.sh` builds; the facade wrapper sets them |
| `WASIX_BROWSER_TEST` | run that wasm test target with the same std instead of building the example |
| `CHROME`, `FIREFOX`, `WEBKIT` | explicit browser executables |
| `BROWSER` | engine for `lifecycle.mjs` (`chromium`, `firefox`, `webkit`) |
| `JSPI` | `1` runs `lifecycle.mjs` on the JSPI profile |

The build scripts run Cargo under `nice -n 19 taskset` with `-j3` to share a
machine with other work.

## Facade tests

```sh
python3 lib/wasix/runtime/tests/browser/check-features.py
node --test lib/wasix/runtime/tests/browser/*.test.mjs
JSPI=1 node lib/wasix/runtime/tests/browser/lifecycle.mjs "$CARGO_TARGET_DIR/browser"
```

`check-features.py` fails if the browser dependency graph gains Tokio, mio, a
native VM or a compiler backend. `lifecycle.mjs` runs the facade example in a
real browser: Ctrl-C of a busy guest, isolated Machines sharing a directory,
signal/kill/wait, output backpressure, a re-entered guest that sleeps, takes a
signal and is killed in a syscall (with `JSPI=1`), and classic-relay TCP
against a local WebSocket relay. Guests run only on the JSPI profile on the current engine
(see [browser.md](../architecture/browser.md#execution-profiles-blocking-and-jspi)),
so run it with `JSPI=1`. With JSPI the test keeps `Atomics.waitAsync` and still
forbids workers that the coordinator did not create; an engine without JSPI
reports `NOTSUP`. `BROWSER=firefox` selects Firefox.

Other scripts in that directory, each taking the runtime directory:

| Script | Purpose |
| --- | --- |
| `example.mjs RUNTIME MANIFEST` | runs the documented example page against a fixture export |
| `baseline.mjs RUNTIME OUT.json` | startup timing and syscall-latency measurement |
| `relay-lifetime.mjs RUNTIME MANIFEST OUT [N]` | `N` (default 50) relay connections in one runtime, then zero workers |

To try the example page by hand:

```sh
node lib/wasix/runtime/examples/browser/serve.mjs \
  "$CARGO_TARGET_DIR/browser" /absolute/fixture-export
```

Then open the printed `/example/index.html` URL. The example uses the no-JSPI
profile, so it does not run guests on the current engine.

## Host runtime smoke

The host crate's harness tests the worker runtime on its own, without the
kernel or a guest program. It lives in the `wlk/` workspace:

```sh
(
  cd wlk
  export CARGO_TARGET_DIR="$PWD/target/browser-host"
  bash crates/host/tests/browser/build.sh
  node crates/host/tests/browser/run.mjs "$CARGO_TARGET_DIR/browser"
  node --test crates/host/tests/browser/protocol.test.mjs
)
```

The runner serves the assets with COOP/COEP on localhost, removes JSPI from
every worker and defaults to `/usr/bin/google-chrome` (override with `CHROME`).
CI instead runs the same smoke through the fixture runner:
`node run.mjs --smoke --b2-smoke --runtime "$CARGO_TARGET_DIR/browser"` in
`tests/wasix/browser`.

Rust unit tests that need the real threaded std use the same script:

```sh
WASIX_BROWSER_WORKSPACE="$PWD" \
WASIX_BROWSER_PACKAGE=wasix-runtime WASIX_BROWSER_FEATURES=browser,wasix1 \
WASIX_BROWSER_TEST=browser_retirement_js \
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=/path/to/wasm-bindgen-test-runner \
bash wlk/crates/host/tests/browser/build.sh
```

Set `WASIX_BROWSER_WORKSPACE` to the repository root when the package lives
outside `wlk/`.

The driver crates' JS adapter test runs with Node alone:

```sh
node --test wlk/crates/stdio-web/tests/web-streams.test.mjs
```

## Foreign memory

```sh
(
  export CARGO_TARGET_DIR="$PWD/target/browser-memory"
  bash lib/wasix/exec/tests/browser/build.sh
  node wlk/crates/host/tests/browser/run.mjs "$CARGO_TARGET_DIR/browser"
)
node --test lib/wasix/exec/tests/browser/memory.test.mjs \
  wlk/crates/host/tests/browser/protocol.test.mjs
```

The build uses the test-only `browser-memory-test` feature of `wasix-exec`.
See [`lib/wasix/exec/tests/browser/README.md`](../../lib/wasix/exec/tests/browser/README.md).

## Guest fixtures

`tests/wasix/browser` runs source-built `tests/wasix` fixtures in a real
browser through the facade example's fixture adapter. Its unit tests and
infrastructure smoke need no runtime:

```sh
(
  cd tests/wasix/browser
  npm ci
  npx playwright install --with-deps chromium
  npm test
  node run.mjs --smoke --artifacts artifacts/transport
)
```

Exporting fixtures needs `wasixcc` and the libc2 sysroots, configured as for
the native suite (see [wasix-suite.md](wasix-suite.md)). Each export mode
reads one allowlist; the matching `-run` mode exports and then runs:

| Export flag | Allowlist | Covers |
| --- | --- | --- |
| `--browser-export` | `allowlist.txt` | base, filesystem, mmap and process fixtures |
| `--browser-accept-export` | `accept-allowlist.txt` | WEBC packages, live VFS, terminal behavior |
| `--browser-net-export` | `net-allowlist.txt` | relay, switch and ICMP networking |
| `--browser-v1-export` | `v1-allowlist.txt` | WASIX v1 guests |

```sh
cargo run --manifest-path tests/wasix/Cargo.toml -p wasix-tests --locked -- \
  --browser-export /absolute/new-export
node tests/wasix/browser/run.mjs --manifest /absolute/new-export/manifest.json \
  --runtime "$CARGO_TARGET_DIR/browser" --artifacts /absolute/new-results
```

`run.mjs` options: `--browser chromium|firefox|webkit`, `--filter SUBSTRING`,
`--repeat N` (a fresh context and runtime per iteration), and
`--fresh-browser` (a browser process per case, for diagnosing context reuse in
Playwright WebKit). The runner removes JSPI from every served module, so on the
current engine it cannot run guests; CI's `fixtures` job is disabled for that
reason. The manifest format, the adapter contract and fixture metadata are
documented in [`tests/wasix/browser/README.md`](../../tests/wasix/browser/README.md),
along with the long-running lanes (`lifetime.mjs`, `shutdown.mjs`,
`worker-close.mjs`, `background.mjs`).

## CI

`.github/workflows/wasixv2-browser.yaml` runs on pull requests touching
`lib/wasix`, `tests/wasix`, `guest/libc` or the lockfiles:

| Job | Does |
| --- | --- |
| `adapter` | `wasix-tests` unit tests, clippy and fmt; runner `npm test`; transport smoke |
| `runtime` | builds the host runtime and runs its smoke; builds the facade, runs `check-features.py`, the JS unit tests and `lifecycle.mjs` with `JSPI=1`; uploads the runtime bundle |
| `fixture-export` | builds the pinned fixture toolchain and exports the v2 and v1 fixture sets |
| `fixtures` | runs the exported fixtures against the runtime; disabled (`if: false`) |

`fixture-export` builds LLVM, `wasixcc`, Binaryen and the EH and asyncify
sysroots from `guest/libc` with `lib/wasix/runtime/tests/browser/prepare-toolchain.sh`,
pinned by `toolchain.env`, into `WASIXV2_BROWSER_TOOLS` (sourced through its
`env.sh`). Only executables, Clang resource headers and the two sysroots are
cached, keyed on the libc tree and the pins. Pull requests can read that cache;
pushes to `main` that change the pins write it. A cold build takes hours.

The `runtime` job checks out the product submodules and fetches the engine
using the cross-dependency GitHub App credentials; see
[engine-development.md](engine-development.md).
