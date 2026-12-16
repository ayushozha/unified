# Browser fixture runner

This directory runs source-built `tests/wasix` fixtures in a real browser
through the `wasix_runtime::browser` facade, with Playwright driving Chromium,
Firefox or WebKit. It implements no executor or syscall itself: the runtime
bundle and its `fixture-adapter.js` come from
`lib/wasix/runtime/tests/browser/build.sh`.

The runner's lane is **SharedArrayBuffer and cross-origin isolation, no JSPI**:
the server removes JSPI from every served JS module. On the current engine a
guest needs JSPI, so this runner cannot run the guest fixtures and CI's
`fixtures` job is disabled. See
[docs/architecture/browser.md](../../../docs/architecture/browser.md#execution-profiles-blocking-and-jspi)
and [docs/workflows/browser-testing.md](../../../docs/workflows/browser-testing.md).

## Run

Use Node 22 or newer. `npm ci` pins Playwright and its browser revisions via
`package-lock.json`. `CHROME`, `FIREFOX` and `WEBKIT` override the executable for
their engine; `capabilities.json` records the actual browser version. Use a new
artifact directory for each run so stale results cannot survive a failure.

```sh
cd tests/wasix/browser
npm ci
npx playwright install --with-deps chromium
npm test
node run.mjs --smoke --artifacts artifacts/transport
```

`--smoke` compiles a tiny WAT module with wabt at runtime and runs it in a
worker against shared guest memory. It checks transport, isolation, capability
reporting and results only (`infrastructureOnly: true`), not WASIX syscalls.
Adding `--b2-smoke --runtime DIR` also runs the host crate's runtime smoke from
a built bundle.

With `wasixcc` and the libc2 sysroots configured as for the native suite:

```sh
# Builds only the selected fixtures; does not need wasmer or native xfail lists.
cargo run --manifest-path tests/wasix/Cargo.toml -p wasix-tests --locked -- \
  --browser-export /absolute/new-export
node tests/wasix/browser/run.mjs --manifest /absolute/new-export/manifest.json \
  --runtime "$CARGO_TARGET_DIR/browser" --artifacts /absolute/new-results
# Export and run in one step (arguments after the export directory go to Node):
cargo run --manifest-path tests/wasix/Cargo.toml -p wasix-tests --locked -- \
  --browser-run /absolute/new-export \
  --runtime "$CARGO_TARGET_DIR/browser" --artifacts /absolute/new-results
```

The export is serial and uses the native suite's fixture compiler, including
each fixture's asyncify setting. `WASIXV2_TESTS_BUILD_DIR` and
`WASIXV2_TESTS_TIMEOUT_SECS` keep their native meanings. A build or metadata
failure goes to the test's `build.log` and the manifest and exits nonzero; the
combined mode still runs the adapter to collect every selected result.

`run.mjs` options:

| Option | Effect |
| --- | --- |
| `--browser chromium\|firefox\|webkit` | engine (default Chromium) |
| `--filter SUBSTRING` | literal name filter; an empty selection fails |
| `--repeat N` | repeat each case with a fresh context and runtime heap |
| `--fresh-browser` | a browser process per case (`isolation: process-per-case`) |

`--repeat` exercises worker startup, fork and TLS/worker retirement each time;
use the same-runtime lanes below to test worker reuse. `--fresh-browser` helps
diagnose engine context reuse: Playwright WebKit has crashed intermittently on
repeated contexts even in the transport-only smoke. Keep failing results from
both modes rather than treating process isolation as a fix.

## Selections

Each export mode reads one allowlist of exact configurations. There is no glob
selection, expected-failure list or automatic capability filtering; a stale or
duplicate name, an empty selection or an unknown directive fails. Export also
rejects `Ignored`, host-only flags, `SkipEngine` and native-only compatibility
directives instead of dropping them.

| Mode | Allowlist | Sources |
| --- | --- | --- |
| `--browser-export`, `--browser-run` | `allowlist.txt` | existing suite fixtures |
| `--browser-accept-export`, `--browser-accept-run` | `accept-allowlist.txt` | `accept/` plus the `tty-pty`, `tty-pty-jobctl`, `tty-mini-shell` fixtures |
| `--browser-net-export`, `--browser-net-run` | `net-allowlist.txt` | `net/` |
| `--browser-v1-export`, `--browser-v1-run` | `v1-allowlist.txt` | `v1/` (WAT) |

### Base selection

`allowlist.txt` comments each entry. It covers exit and output flushing,
argv/env/auxv, entropy, clocks (CPU time uses active wall time), sleeps and
timerfd, memfs I/O and directory cookies, rename/link/`openat2` containment,
copied private and shared file mappings, asyncify fork with an independent
heap, `proc-fork-lifetime` (500 children from one parent), and `execve` from a
snapshotted mount. Expectations are those of the native fixtures.

Not covered here because the platform lacks them: native host directory paths
(`fs-mapped-dir` needs a provider mount), host port publication and host
`/proc` without explicit providers, `mprotect` traps, coherent `MAP_SHARED`
across separate guest memories, and shared-page AIO/`io_uring` rings.

### Packages, live VFS and terminals

`BrowserAcceptance` metadata carries `packageVersion` (2 or 3), an optional
named `command`, `liveVfs` and ordered `actions`. Each action waits for its
nonempty `after` output marker, then sends bounded input bytes, resizes the
console (`[rows, cols, xpixel, ypixel]`), hangs up, closes input, or runs the
live VFS scenario. Every action must run before EOF. Marker lines use one guest
write; echo stays in the kernel.

- **Packages.** The browser builds and parses real WEBC v3 or v2 bytes,
  installs dependencies and extra packages, and runs a default or named command.
  It checks annotations, cwd and environment precedence, extra-command
  collisions, subdirectory containment and writable package overlays. Missing
  commands or dependencies and invalid bytes fail.
- **Live VFS.** A guest holds a file open while the embedder writes, renames,
  unlinks and replaces it with explicit credentials. Foreign credentials give
  `EACCES`, a readonly mount `EROFS`, and a test provider `EIO`.
- **Terminals.** Canonical echo and erase, Ctrl-D followed by more input, raw
  control bytes, `SIGWINCH` with every winsize field, background `SIGTTIN` then
  foreground Ctrl-C, and hangup under reading and busy guests. Closing input is
  a persistent hangup, distinct from Ctrl-D. Linux
  `drivers/tty/tty_io.c:__tty_hangup` swaps file operations before signalling
  the session, so EOF can arrive before `SIGHUP`; the tests wait for the signal.

### Networking

`BrowserNetwork` selects a profile: `classic`, `fidelity`, `absent`, `refused`,
`disconnect`, `overflow`, `ingress`, `peer`, `ephemeral`, `switch4` or
`switch6`. Unknown profiles fail. The runner starts fresh local TCP, UDP and
relay services per case and injects their ports and the relay URL; no external
DNS or internet is used. Python 3 on Linux provides the urgent-data service
(`network-urgent.py`, real `MSG_OOB`, `SO_OOBINLINE` and `SIOCATMARK`).

Coverage: classic TCP and UDP over IPv4 and IPv6 (empty datagrams, peek,
truncation), A/AAAA/PTR/raw DNS, FIN with a writable reverse half, reset, host
UDP send errors, urgent data and `POLLPRI`, bounded writes and ingress overflow
(`ECONNABORTED`), missing provider, refusal (`ENETDOWN`) and disconnect,
TCP and UDP publication including port zero, two Machines over a relay
publication, two Machines on one in-runtime switch, and real host ICMP
port-unreachable for connected and unconnected UDP with `IP_RECVERR` quotes.
The provider records are described in
[RELAY-FIDELITY.md](../../../wlk/crates/vnet-web/RELAY-FIDELITY.md).

### WASIX v1

The `v1/` fixtures are WAT, built by the ordinary shell compiler with
Binaryen's `wasm-as` and `wasm-opt` on `PATH`. Their
`BuildEnv: WASIXCC_TARGET=wasm32-wasix` permits legacy imports. They cover
static output, preopens, shared-memory threads and futexes, tty defaults,
spawn with file actions, vfork/exec, fork, loopback sockets, console mode
changes, file-identity command defaults, and HTTP. An `unreachable` trap must
exit with `SIGILL` (132).

`BrowserConsole` and `BrowserHttp` are boolean metadata;
`BrowserCommandDefaults` passes typed JSON to the file-identity API.
`BrowserHttp` grants a `fetch` provider and sets `HTTP_BASE` to an ephemeral
cross-origin mock (`http-server.mjs`) that covers binary GET/POST, status 500,
CORS denial, connection failure and timeout.

## Manifest and adapter contract

Manifest version 1 is
`{version: 1, lane: "sab-isolated-no-jspi", tests: [...]}`. Each test has a
name, export status, assets path, `main.wasm`, `timeoutMs`, args, env (ordered
pairs), stdin bytes, nullable `cwd`/`user`/`programName`, `buildEnv`, mounts and
expected exit code, output and files. Null fields mean the embedding's
defaults; default credentials match native v2 (uid/gid 1).

A mount is `{guest, entries}`. Each entry has a relative UTF-8 path (empty for
the root), a kind (`directory`, `file`, `symlink`), mode bits, and file bytes or
a symlink target. Symlinks are never followed on the export host. `$temp`
becomes an empty 0700 directory. Absolute host mounts, escaping paths, special
files and unmapped expected-file paths fail the export. A mount is an initial
snapshot, not a live host directory.

The runner imports `/runtime/fixture-adapter.js`, whose required export is:

```js
export async function runFixture(test, assetsBaseUrl) {
  // Assemble a fresh Machine from the test metadata. All Promise-based I/O
  // runs off task workers. Await process exit, output drain and worker shutdown.
  return { exitCode, stdout: byteArray, stderr: byteArray,
           files: [{ path: "/guest/expected-file", data: byteArray }] };
}
```

Errors reject; `error` or `truncated` results fail. Stdin closes after its
bytes. Empty expected output means no assertion; otherwise trimmed lines are
compared. Expected files must match exactly after exit. The runner validates
each guest module before invocation so unsupported Wasm features fail visibly.

## Server, capabilities and artifacts

`server.mjs` binds 127.0.0.1, sends COOP `same-origin`, COEP `require-corp` and
CORP `same-origin` on every response, and confines files to registered roots.
It removes JSPI before every served JS module (V8 flags alone did not disable
shipped JSPI), then probes for its absence on the page and in a worker.
`serve(..., { disableJSPI: false })` keeps JSPI for callers that need it.
Required capabilities are a secure context, cross-origin isolation,
`SharedArrayBuffer`, shared Wasm memory, Atomics and a blocking worker wait.
Each test gets a fresh browser context, closed on success, failure or timeout.

Artifacts: `capabilities.json`, aggregate `results.json`, numbered per-test
JSON, console and request errors, raw stdout/stderr, the input manifest, and the
WAT source for the smoke. Console capture and guest output are bounded;
guest-output truncation fails. An empty run never passes, and a startup failure
marks every selected test failed.

## Same-runtime lanes

These keep one runtime heap and coordinator across iterations and require every
worker to disappear after shutdown. They need the facade example's extra entry
points and a source export.

```sh
node lifetime.mjs RUNTIME MANIFEST OUT [REPEAT=500] [BROWSER=chromium] \
  [FILTER=proc-fork/default] [ENTRY=run_fixture] [FAULT]
node shutdown.mjs RUNTIME MANIFEST OUT chromium,firefox [REPEAT=3]
node worker-close.mjs RUNTIME OUT BROWSER [REPEAT=5]
xvfb-run -a node background.mjs RUNTIME OUT chromium|firefox
```

- **`lifetime.mjs`** prewarms an eight-task pool and records worker count,
  copy-service retirements, shared-heap size and a UI heartbeat. Chromium on
  Linux also records renderer RSS and virtual reservations. After 25 iterations
  the gates allow a 16 MiB shared-heap range, a fixed worker pool, 2 GiB RSS and
  a 16 GiB reservation range; a 500-iteration fork lane must have performed
  both copy and task-realm retirements. Worker targets are counted
  browser-wide through CDP, including unattached ones. Entries
  `lifetime_smoke` and `admission_smoke` stress canceled waits, timers, kills
  and admission limits; a final `bootstrap`, `task` or `timer` argument
  injects a worker failure, and `throttled` delays timer callbacks by 50 ms.
- **`shutdown.mjs`** repeats the no-Rust worker-close control and real
  Machine/fork teardown with injected timer-driver death, keeping the
  zero-worker gate on every repetition.
- **`worker-close.mjs`** reduces shutdown to the real coordinator with fake JS
  workers, for an empty and a large compiled module, without running runtime
  Rust.
- **`background.mjs`** measures real background-tab timers: 80 requested
  500 ms sleeps while a native second tab is selected, with ten 100 ms
  foreground controls before and after. Every sleep must reach its deadline
  and the page must stay `hidden`. It needs the full Chromium and Firefox
  builds, Xvfb and xdotool. Because Playwright forces pages focused,
  `native-tabs.mjs` and `prepare-background-firefox.py` use private copies of
  the driver or browser with only those focus overrides removed; the scripts
  reject unknown source layouts.

No lane uses a GC API or a browser GC flag. Keep the JSON from failed resource
gates: a completed fixture count never overrides a disposal failure.
