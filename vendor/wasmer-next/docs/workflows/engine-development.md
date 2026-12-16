# Developing against wasmer-engine

The engine is a Git dependency on
[wasmerio/wasmer-engine](https://github.com/wasmerio/wasmer-engine), branch `main`,
pinned by `Cargo.lock`. [engine.md](../architecture/engine.md) explains the split;
this page covers fetching it, moving the pin, working on the engine and this
repository together, and the CI credentials.

Engine implementation tests (unit, WAST, Miri, backend tests) and V8 provider
production belong in wasmer-engine; use that repository's `TEST.md` and its
backend-filtered runner for a failing WAST test. This repository keeps the
CLI, C API, N-API, SDK, Swift and WASIX v2 integration tests.

## Fetching

wasmer-engine is public, so anonymous HTTPS fetches work locally. Cargo names
it by its old URL, `https://github.com/wasmerio/wasmer-runtime`, which GitHub
redirects. If your Git configuration rewrites GitHub URLs or Cargo's built-in
Git client has trouble with the redirect, set:

```bash
export CARGO_NET_GIT_FETCH_WITH_CLI=true
```

The private submodules `lib/gui`, `lib/webgpu` and `lib/media` need GitHub access
to those repositories; Cargo cannot load the workspace without them. See
[build.md](build.md) for submodule setup.

## Moving the pin

Update both lockfiles to the head of the engine's `main`:

```bash
cargo update -p wasmer-engine
cargo update --manifest-path lib/webgpu/Cargo.toml -p wasmer-engine
```

The manifests use a caret requirement beginning at a published version. For
example, `8.0.0-alpha.1` also accepts `8.0.0-alpha.2`. Use
`python3 scripts/release.py wasmer sync --engine-version X` to change the
published baseline ([release.md](release.md#the-engine)).

All engine packages share one Git source, so they move together. Check that
`Cargo.lock` then names a single revision for every package whose `source` is
`git+https://github.com/wasmerio/wasmer-runtime?branch=main#...`. A new engine
revision can force transitive lock updates through its own dependency
constraints; keep those. Push the WebGPU lock update before committing its
submodule pointer. `wlk/Cargo.lock` is independent and does not change.

A manifest or lock change runs every product CI area (see [ci.md](ci.md)).

## Patching the engine locally

To build this repository against a local engine checkout, add a temporary patch
for every engine package involved, all pointing into the same checkout:

```toml
[patch."https://github.com/wasmerio/wasmer-runtime"]
wasmer-engine = { path = "../wasmer-engine/lib/api" }
wasmer-types = { path = "../wasmer-engine/lib/types" }
wasmer-vm = { path = "../wasmer-engine/lib/vm" }
wasmer-compiler = { path = "../wasmer-engine/lib/compiler" }
wasmer-compiler-cranelift = { path = "../wasmer-engine/lib/compiler-cranelift" }
# ... and every other engine package in Cargo.lock
```

Use the package paths of your checkout. Rules:

- **Patch every engine package**, not just the one you changed. A partial patch
  gives two source identities for the engine's types, which do not unify.
- **Registry packages that bring their own engine** need matching
  `[patch.crates-io]` entries to the same source. Never mix engine type
  identities.
- **Do not commit patches.** Land the engine change in wasmer-engine, remove the
  patch, then move the pin to the pushed revision (`cargo update -p
  wasmer-engine`) and commit the lock.
- **Changing the URL** requires changing `lib/webgpu`'s manifest in the same
  step, since it uses the same source.

## V8

The V8 backend's build script, in the engine, downloads a prebuilt V8 provider.
That download is separate from Git access to the engine and may need
`GH_TOKEN` or `GITHUB_TOKEN`. To use a local build instead, set
`WASMER_V8_ARTIFACT_DIR` to an absolute directory containing `lib/libv8.a`
(`lib/v8.lib` on Windows) built for the engine's provider ABI; the override is
authoritative. The engine's own documentation lists the archive hashes and
platform requirements. There is no V8 archive for `x86_64` musl.

N-API (`lib/napi`) builds against its own V8 provider. `scripts/nix/v8-prebuilt.nix`
pins that release for Nix builds.

## CI credentials

CI fetches the engine and the private submodules with a GitHub App installation
token. Owner prerequisites:

- A GitHub App with repository permission **Contents: read-only**, installed on
  the `wasmerio` organization with access to `wasmer-engine`, `gui`, `media` and
  `webgpu`. Grant access before a workflow asks for it: a token request naming a
  repository the app cannot read fails the job. The app needs no access to this
  repository or to wasmerio/napi (public).
- Actions secrets `CROSS_DEPENDENCY_GITHUB_APP_CLIENT_ID` (the app's client ID)
  and `CROSS_DEPENDENCY_GITHUB_APP_PRIVATE_KEY` (the PEM private key), on this
  repository or as organization secrets available to it.

How a job uses them:

1. A credentials check fails the job with an explicit error when the secrets are
   missing. Fork pull requests have no secrets, so they fail rather than skip;
   run them as a trusted run. Never expose the secrets to untrusted fork code.
2. `actions/create-github-app-token@v3` mints a token for owner `wasmerio`,
   repositories `gui`, `media`, `wasmer-engine` and `webgpu`, with
   `permission-contents: read`.
3. `actions/checkout` runs with its default `GITHUB_TOKEN` and leaves submodules
   alone, because that token cannot read the private ones.
4. `.github/actions/setup-runtime` takes the minted token. It writes it, and the
   job's `GITHUB_TOKEN`, to mode-600 files under `$RUNNER_TEMP/git-auth`,
   configures path-scoped credential helpers for the engine and private
   submodules (with and without `.git`) and a fallback for other `github.com`
   fetches, sets `CARGO_NET_GIT_FETCH_WITH_CLI=true`, verifies `main` of the
   engine with `git ls-remote`, and initializes product submodules. It runs in bash on
   Linux, macOS and Windows.

Containerized jobs (the RISC-V builds) mount `$RUNNER_TEMP/git-auth` read-only at
the same path and set `GIT_CONFIG_GLOBAL` to the saved `gitconfig` there.
Installation tokens expire after one hour and are revoked when the job ends, so
dependency fetches must finish within that time.

The sealed WLK jobs (`wlk.yml`) do not fetch the engine and need no credentials.
`ci_success` still rejects failed or cancelled jobs and accepts intentional
skips.

## Current limitations

- **Nix.** `flake.nix` still selects LLVM 22, while the engine's LLVM backend
  needs LLVM 23, and the flake does not vendor the engine's Git dependency. Nix
  builds are not expected to work against the current engine.
