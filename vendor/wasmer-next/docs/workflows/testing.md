# Testing

Tests are spread over three places: the product workspace (root `Cargo.toml`),
the sealed WLK workspace (`wlk/`), and guest programs built from C sources with
`wasixcc`. The root `Makefile` defines the product test targets; CI runs them as
described in [ci.md](ci.md).

| Suite | Where | Run with |
| --- | --- | --- |
| Product workspace tests | `lib/*`, `examples/` | `make test`, or `cargo test -p <crate>` |
| WASIX crates and generated bindings | `lib/wasix/*` | `cargo test -p wasix-runtime ...` (see below) |
| WLK kernel crates | `wlk/crates/*` | `cd wlk && cargo nextest run --workspace --locked` |
| WASIX v1 adapter | `lib/wasix/v1-adapter/tests/` | `make test-wasix1` |
| C API | `lib/c-api-wasix/{tests,examples}` | `make test-capi` |
| CLI integration | `tests/integration/cli` | `make test-integration-cli-ci` |
| Registry package smoke tests | `tests/integration/real-packages` | `make test-real-packages` |
| WASIX v2 guest suite | `tests/wasix` | `make test-wasix`, see [wasix-suite.md](wasix-suite.md) |
| Browser suites | `tests/wasix/browser`, `lib/wasix/runtime/tests/browser` | see [browser-testing.md](browser-testing.md) |

Engine unit, WAST spec, backend, Miri, benchmark and fuzz tests live in
wasmerio/wasmer-engine, together with its `tests/ignores.txt`. Do not add engine
tests or engine ignores here; see [engine-development.md](engine-development.md).

## Test fixtures

Many CLI, package, cache and C API tests read fixtures from the
`wasmer-test-files` submodule. It is opt-in (`update = none`). The make targets
that need it depend on `make test-fixtures`, which runs:

```bash
git submodule update --init --recursive --checkout -- wasmer-test-files
```

Run that yourself before calling `cargo test` directly on those crates.

## Product workspace

```bash
make test                      # test-all + test-examples
make test-all                  # workspace tests with cargo-nextest, then doc tests
make test-wasmer-cli           # lib/cli tests
make test-examples             # the root examples/
make check-package-features    # wasmer-package's `execution` and `authoring` feature sets
make test-packages             # test-all, check-package-features and test-wasmer-cli
```

`test-all` passes the detected compiler backends as features (see
[build.md](build.md#compiler-backends)) and excludes crates tested separately:
the CLI, the C API, the CLI and iOS integration tests, Swift and N-API. `test-all`
needs [cargo-nextest](https://nexte.st/); `make require-nextest` installs it. CI
uses the `ci` profile in `.config/nextest.toml` (retries, slow-test timeouts).

For a single crate, `cargo test -p <crate>` is usually enough.

The CLI tests in `lib/cli/tests/napi.rs` require the `napi-v8` feature, which
the product test matrix leaves disabled. On native Linux with Cranelift, run
`cargo test --locked -p wasmer-cli --features cranelift,napi-v8 --test napi`.

## WASIX crates

The engine-facing WASIX crates (`lib/wasix/*`) and the product crates that depend
on them are tested together. For a native Unix build, run:

```bash
cargo test --release --locked \
  -p wasix-runtime -p wasix-exec -p wasix-dylink -p wasix-codegen \
  -p wasmer-sdk -p wasmer-package -p wasmer-package-sdk \
  -p wasmer-backend-api -p wasmer-config -p wasmer-module-cache
cargo test --release --locked -p wasmer-c-api-imports-extension \
  --no-default-features --features wat,sys-default
```

Other checks for this area:

| Command | Checks |
| --- | --- |
| `cargo test --locked -p wasix-exec --test generated` | the generated kernel and exec bindings match the canonical WIT |
| `cargo test -p wasix-codegen --test guest_libc --locked` | the generated guest libc C glue, including the syscall number header |
| `make check-wasixv2-wasm` | the kernel, web host, exec, v1 adapter and facade compile for `wasm32-unknown-unknown`, each feature set in its own Cargo invocation |

The generated-code checks have bless modes (`WASIXV2_CODEGEN_BLESS=1`,
`WASIXV2_LIBC_BLESS=1`); when to use them is described in
[abi-changes.md](abi-changes.md). `make check-wasixv2-wasm` is compile-only:
a driver compiling for wasm does not mean it works in a browser.

## WLK kernel crates

WLK is its own workspace with its own toolchain and lockfile; root `make lint`
and root `cargo test` do not reach its tests. Run them from `wlk/`, as its CI does
([ci.md](ci.md#wlk-workflow)):

```bash
cd wlk
cargo fmt --all -- --check
python3 scripts/check-engine-free.py      # WLK must not depend on the engine
cargo clippy --workspace --all-targets --locked -- -D clippy::all
cargo nextest run --workspace --locked
node --test crates/host/tests/browser/protocol.test.mjs
```

Feature-specific profiles (the Tokio host, the terminal profile, the browser host
and web drivers for `wasm32-unknown-unknown`) are checked separately; copy the
exact commands from `.github/workflows/wlk.yml`.

`wlk/crates/vnet-web/tests/classic_wire.rs` pins the wire format of the stock v1
network relay with golden bytes, captured from the relay's own record types. It is
the reference for that protocol; change the bytes only when the protocol itself
changes.

## WASIX v1 adapter

Fixes to the v1 (WASIX v1 / WASI preview1) adapter get tests in
`lib/wasix/v1-adapter/tests/`. The Rust tests there run WAT and source-built C/C++
guests against the v1 imports through `wasix_runtime::Machine`. Keep these fixtures out
of the WASIX v2 suite in `tests/wasix/`.

```bash
WASIX1_TEST_CC=wasixcc make test-wasix1
```

`make test-wasix1` runs `cargo nextest` on `wasix-v1-adapter` with 64 MiB thread
stacks (`RUST_MIN_STACK=67108864`), which the tests need.

The guests need a WASIX v1 C compiler: `wasixcc` v0.4.3 with the wasix-libc
sysroot pinned by `WASIX_LIBC_SYSROOT_TAG` in `.github/ci-constants.env`.

| Test binary | Guests | Compiler |
| --- | --- | --- |
| `c_suite` | the C/C++ suite in `tests/wasm_tests/` | `WASIX1_TEST_CC`, else `wasixcc` on `PATH`; skipped if neither exists |
| `fs`, `net` | C smoke programs in `tests/c/` | `WASIX1_TEST_CC` only; skipped if unset |

The C suite uses the same `//#Directive:` syntax as the v2 suite (see
[wasix-suite.md](wasix-suite.md#fixtures)). Its lists live next to the cases:

- `tests/wasm_tests/expected-failures.txt` lists cases that fail today, each with a
  `# reason`. An unexpected failure or an unexpected pass fails the suite.
- `tests/wasm_tests/excluded.txt` lists cases that cannot work here, with reasons.
- `WASIX1_TESTS_FILTER=<substring>` selects cases.
- `WASIX1_TESTS_BLESS=1` rewrites the expected-failures list. Review every changed
  reason before committing.

CI runs the v1 stage on Linux x86-64 and ARM64 (GNU); the C suite runs only on
x86-64.

## C API

```bash
make test-capi           # build-capi, package-capi, then the crate and C tests per backend
make test-capi-v8        # build and package V8, then run C integration tests and examples
```

`make test-capi-ci` runs the per-backend steps without building first:
`test-capi-crate-<backend>` runs the crate's Rust tests and
`test-capi-integration-<backend>` builds and runs the C tests in
`lib/c-api-wasix/tests` and the examples in `lib/c-api-wasix/examples` against
`package/`. LLVM and Singlepass are excluded from this matrix
([build.md](build.md#c-api)).

## CLI integration tests

`tests/integration/cli` runs the `wasmer` binary as a subprocess. See its
[README](../../tests/integration/README.md).

```bash
make test-integration-cli-ci
```

This builds the release CLI, adds the `wasm32-wasip1` Rust target and runs the
suite with nextest. `tests/snapshot.rs` stores the output of `wasmer run` as
[insta](https://insta.rs/) snapshots in `tests/snapshots/`. To update them:

```bash
cargo install cargo-insta
cd tests/integration/cli
cargo insta test --review -- snapshot
```

Tests that deploy, publish or create apps on the Wasmer backend read
`DEV_BACKEND_CIUSER_TOKEN`; without it they skip or fail.

`make test-integration-ios` runs the iOS integration crate
(`tests/integration/ios`).

## Registry package smoke tests

`make test-real-packages` builds the debug CLI and runs Bash, PHPix,
static-web-server and WordPress from the Wasmer registry through the WASIX v2
adapter. Details, requirements (network, Docker for WordPress) and the
`WASMER_BIN` / `REAL_PACKAGES_ARGS` overrides are in
[`tests/integration/real-packages/README.md`](../../tests/integration/real-packages/README.md).

`tests/wasmer-argus` is a separate tool that fetches packages from a registry and
checks that they compile (and optionally run) with a chosen backend; see its
[README](../../tests/wasmer-argus/README.md).

## WASIX v2 guest suite and benchmarks

The source-built WASIX v2 guest suite (own fixtures, musl's libc-test, the Open
POSIX Test Suite and LTP) and the syscall and performance benchmarks are described
in [wasix-suite.md](wasix-suite.md).
