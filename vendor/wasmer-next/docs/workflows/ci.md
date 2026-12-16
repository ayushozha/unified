# Continuous integration

CI runs on GitHub Actions. Workflows live in `.github/workflows/`, shared steps in
`.github/actions/`, and shared pins in `.github/ci-constants.env`. The `Makefile`
targets that CI calls are the same ones you run locally
([build.md](build.md), [testing.md](testing.md)).

## Workflows

| Workflow | Runs on | What it does |
| --- | --- | --- |
| `test.yaml` (test-sys) | pushes to `main`, `edge`, `with-ci-.*`; every PR; merge queue; manual | product builds and tests |
| `wlk.yml` | changes under `wlk/` or to the workflow itself | the sealed WLK workspace; see [below](#wlk-workflow) |
| `guest-libc.yml` | changes to `guest/`, `lib/wasix/codegen/`, root manifests or toolchain | generated C glue check; libc2 sysroot builds and smoke tests |
| `wasixv2-browser.yaml` | changes to `lib/wasix/`, `tests/wasix/`, `guest/libc/`, root manifests; manual | browser adapter, runtime and fixture suites ([browser-testing.md](browser-testing.md)) |
| `build.yml` | pushes to `main`, `v*` tags, release PRs (`release-*` branches), manual | release builds and the draft GitHub release; a version with a pre-release part becomes a prerelease ([release.md](release.md)) |
| `release-crates.yml` | manual | publishes the `wlk` or `wasmer` crate family to crates.io, or dry-runs it ([release.md](release.md)) |
| `documentation.yaml` | pushes to `main` touching `lib/` or manifests | `make package-docs`, published to GitHub Pages |
| `typos.yaml` | pushes and PRs to `main` | spell check with `crate-ci/typos` (configuration in `.typos.toml`) |
| `patchsmith-test.yml` | a `/patchsmith test` PR comment by a maintainer; manual | dispatches the Python compatibility tests in wasmerio/compat-tests against the PR branch (same-repository PRs only) |
| `cache-bucket-cleanup.yaml` | daily | deletes objects older than seven days from the R2 build cache (`.github/s3-cache-cleanup.py`) |
| `capi-darwin-native-v2.yml`, `napi-darwin-native-v2.yml` | manual | C API and N-API on native ARM64 macOS for a given commit |
| `wlk-macos-host-manual.yml`, `wlk-macos-terminal-manual.yml` | manual | WLK's macOS host filesystem and terminal tests for a given commit |

Run the manual macOS workflows when a change touches macOS-specific host code;
the regular macOS jobs only cover what `test.yaml` runs.

## The test-sys workflow

`Tests CI` aggregates the required jobs in `test.yaml`. It fails if any of
its dependencies failed or was cancelled. A job skipped by the path or
platform filters does not block the check.

### Change-based selection

The first job runs `.github/ci-changes.py`, which diffs the event (PR merge base
to head, push before to after, or merge-group base to head) and maps changed paths
to areas:

| Area | Paths | Adds |
| --- | --- | --- |
| integration | `wlk/`, `lib/wasix/`, `lib/sdk/`, `lib/c-api-wasix/`, `lib/c-api-imports-extension/`, `lib/napi/`, `lib/gui`, `lib/webgpu`, `lib/media`, `tests/wasix/` | WASIX v2 wasm checks, C API builds, and everything in product |
| product | `lib/cli/`, `lib/package/`, `lib/package-sdk/`, `lib/backend-api/`, `lib/config/`, `lib/module-cache/`, `tests/integration/`, `examples/` | CLI build and check, test stages, RISC-V build, product workspace job |
| none | `docs/`, other `*.md` files, `LICENSE`, `ATTRIBUTIONS` | nothing; lint is skipped too (cargo-deny always runs) |

The selector checks area paths first. For example, editing
`wlk/README.md` selects integration and product jobs.

Any other path (root manifests, `Cargo.lock`, toolchain files, `.github/`,
`scripts/`, `guest/`, a new directory) selects everything. So do manual runs and
any error while computing the diff, including missing history: uncertainty runs
the full suite. When you add a top-level directory or crate, decide which area it
belongs to and update `select()` in `.github/ci-changes.py`; otherwise every
change to it runs all of CI.

`.github/test_ci_changes.py` tests the selection logic with real Git histories and
event payloads, and runs as the first step of the same job. Run it locally after
editing the selection:

```bash
python3 .github/test_ci_changes.py
```

### Jobs

| Job | Runs when | Content |
| --- | --- | --- |
| Code lint | any code change | `make lint` with all backends enabled; fails if the tree changed; checks that the wasix-libc sysroot and WASIX Rust toolchain pins in `ci-constants.env` are the latest releases |
| cargo-deny | always | `cargo deny --locked check` with `deny.toml` for the product workspace and for `wlk/` ([advisories](#advisories-and-licenses)) |
| Build docs.rs | any code change | `make test-build-docs-rs-ci` (nightly rustdoc with each crate's docs.rs features) |
| Dependency cooldown | any code change | `cargo +nightly update` under the publish-age policy; non-blocking |
| WASIX v2 wasm check | integration | `make check-wasixv2-wasm-<component>` for `core`, `webhost`, `exec`, `wasix1`, `facade` |
| Build | product | the `build_targets` matrix from `ci-changes.py` (CLI, `make check`; plus C API and C API with V8 for integration) on Linux x64/arm64/musl, macOS arm64, Windows MSVC and GNU |
| Test | product | the `test_stages` matrix (below) on Linux x64/arm64/musl and macOS arm64 |
| RISC-V build | product | cross-build of the CLI and C API with Cranelift in a Docker image |
| Product workspace and NAPI | product | `cargo check --workspace`, the generated-bindings check, and a `wasmer-napi` build |

Test stages: WASIX v1 adapter tests (`make test-wasix1`), WASIX and product tests
(the command in [testing.md](testing.md#wasix-crates)), `check-package-features`,
`test-wasmer-cli`, `test-examples` and `test-integration-cli-ci`. The v1 stage does
not run on macOS or musl, and the v1 C suite runs only on Linux x64. Windows test
jobs are currently disabled, and Windows build jobs do not fail the run.

The WASIX v2 guest suite ([wasix-suite.md](wasix-suite.md)) is not run in CI:
it needs a wasixv2-capable `wasixcc`, the wasix-org LLVM fork and libc2 sysroots,
none of which has a pinned release yet.

### Labels

On pull requests, macOS jobs (build and test) run only when the PR has the
`macos` label, and musl test jobs only with the `musl` label. Add the label when a
change touches platform-specific code. Pushes and merge-queue runs always include
them.

## WLK workflow

`wlk.yml` runs for changes under `wlk/` or to the workflow itself. It checks out `wlk/` alone (sparse
checkout), which keeps WLK honest about not depending on the product workspace,
and works with WLK's own toolchain (1.96) and lockfile.

| Job | Content |
| --- | --- |
| Native check, lint, and tests | `cargo fmt`, `scripts/check-engine-free.py`, `cargo check`, the Tokio host profile, Clippy, browser protocol tests under Node, `cargo nextest run --workspace` |
| Native terminal leases | terminal profile tests and Clippy on Ubuntu and macOS |
| wasm32 feature profiles | browser host and web drivers for `wasm32-unknown-unknown` |

WLK dependencies are checked by the cargo-deny job in `test.yaml`, not here.

## Credentials and runners

Cargo fetches the engine from wasmerio/wasmer-engine, and the `lib/gui`,
`lib/media` and `lib/webgpu` submodules are private. Jobs that build mint a
Contents-read token for those repositories with a GitHub App
(`CROSS_DEPENDENCY_GITHUB_APP_CLIENT_ID`, `CROSS_DEPENDENCY_GITHUB_APP_PRIVATE_KEY`)
and pass it to `.github/actions/setup-runtime`, which configures Git credential
helpers for Cargo and checks out the submodules. The checkout step keeps its
default `GITHUB_TOKEN`, which is also used for public github.com fetches to avoid
anonymous rate limits. Pull requests from forks do not get these secrets, so their
builds fail until a maintainer runs them from a trusted branch. Owner-side setup
of the App is described in [engine-development.md](engine-development.md).

`.github/actions/load_toolchain` reads the Rust channel from
`rust-toolchain.toml` so every job uses the pinned toolchain.

Linux jobs run on self-hosted runners: `aux-pub-*` for pull requests and
`aux-pub-trusted-*` for pushes. Only trusted runs can write the shared S3 build
cache; PR runs read it.

## Constants

`.github/ci-constants.env` holds pins shared by several workflows and loaded into
`GITHUB_ENV`:

| Variable | Pins |
| --- | --- |
| `WASIX_LIBC_SYSROOT_TAG` | the wasix-org/wasix-libc release used by `wasixcc` in test jobs (the v1 adapter C suite) |
| `WASIX_RUST_TOOLCHAIN_TAG` | the wasix-org/rust toolchain release for Rust WASIX test fixtures |

The lint job fails when either is older than the latest upstream release, so bump
them when it does. Guest libc pins are separate, in
`guest/libc/wasixv2/toolchain.env`.

## Advisories and licenses

The product workspace and WLK (`--manifest-path wlk/Cargo.toml`) are both
checked by `cargo deny` with the shared [`deny.toml`](../../deny.toml), on every
run. A new advisory fails CI. Fix it by updating the dependency where a patched version exists; add an
ignore only for an advisory that has no fix and does not apply, with the reason in
a comment next to the ID.

Ignored advisories, all "unmaintained" notices without a patched release:

| Advisory | Crate | Why it stays |
| --- | --- | --- |
| RUSTSEC-2024-0436 | `paste` | a direct dependency of `wasmer-c-api-wasix`; no maintained drop-in |
| RUSTSEC-2025-0141 | `bincode` | see below |
| RUSTSEC-2026-0173 | `proc-macro-error2` | transitive |
| RUSTSEC-2023-0089 | `atomic-polyfill` | not in the current `Cargo.lock`; the ignore is inert |

WLK pins `bincode = "=2.0.1"` because bincode defines the bytes of two active wire
protocols: the remote network provider messages in `wlk-vnet` and the
websocket relay protocol in `wlk-vnet-web`, both using `config::legacy()`
(little-endian, fixed-width integers). A replacement must reproduce those bytes
exactly and reject the same malformed, truncated, oversized and trailing input with
the same errors. The `bincode-next` fork does not: its Serde sequence decoder turns
an element's `UnexpectedEnd` into the end of the sequence, so it accepts a message
that declares more elements than it contains, and it drops the decode byte-limit
accounting. It was therefore not adopted.

WLK requires Tokio 1.53.3 or newer (RUSTSEC-2026-0386, unsafe descriptor
registration through `AsyncFd`'s former safe constructors). WLK does not use
`AsyncFd`; code that adds it must use the unsafe `register` API and keep the
descriptor valid and unchanged for the registration's lifetime.

`deny.toml` also allows a fixed set of permissive licenses. `wasmer-compiler-singlepass`
and `wasmer-compiler-llvm` are BUSL-1.1 and listed as explicit exceptions; any other
new license fails the check.

`.cargo/config.toml` enforces a dependency cooldown: Cargo resolves only crate
versions published at least three days ago (`global-min-publish-age`), which needs
nightly Cargo to take effect. The non-blocking cooldown job reports whether
eligible updates exist.
