# RL-20 · Research: a versioned registry for RL environments and verifiers

## Problem

An RL environment in this repo is a loose WAT or Wasm file plus numbers that live in the caller's code: page limit, fuel, action count, which exports to call and how to score. Nothing ties those together, names a version, or notices when a file changed. Two trainers can say "episode" and run different programs. RL-20 asks for environments and their verifiers to be published as versioned `.webc` packages and found again by name and version.

## What was searched

`git grep` over `vendor/wasmer-next`, `vendor/wasmer-engine`, `benchmarks/wlk` and `knowledge-base/index` for `webc`, `registry`, `content addressed`, `from_in_memory`, `PackageCache`, `VersionReq`, `verifier`, `grade` and file locks; then the files below were read.

| What exists | Where | Used here? |
| --- | --- | --- |
| Environments as import-free modules with `reset(i64) -> i32` and `step(i32) -> (i32, f64, i32, i32)` | `lib/sdk/world/src/lib.rs` (`Program::with_config`, `World::reset_episode`, `World::step`) | Yes. This is the world a resolved environment is loaded into. |
| Python adapters: Gymnasium (INT-07), OpenEnv (INT-05), Verifiers (INT-06) | `lib/sdk/rl-python/python/wasmer_rl/` | Not changed. All take a `World` and an action count, which the new manifest records. |
| World builder and CLI drivers | `benchmarks/wlk/world_builder.py`, `world_cli.py` | They pass a path and limits by hand; this is the baseline for the benchmark. |
| Building a `.webc` v3 from memory | `lib/package/src/package/package.rs` (`Package::from_in_memory`, `serialize`) | Yes, for packing. |
| Decoding a `.webc` | `lib/package/src/utils.rs` (`from_bytes`) | Yes, for loading. |
| Package cache by hash | `lib/package/src/loader.rs` (`FileSystemCache`) | No. It has no names or versions, `lookup_impl` opens the file without hashing it, and it brings the async HTTP download stack. |
| Dependency resolver and remote registry source | `lib/package/src/resolver/` | No. It speaks to the Wasmer backend and an RL environment has no dependencies. |
| `sha256:<hex>` digest type | `lib/config/src/package/package_hash.rs` (`PackageHash`) | Yes. |
| Compiled-artifact cache and checkpoint store | `vendor/wasmer-engine/lib/engine/src/entities/artifact_cache_and_dag.rs` (ENG-20) | No. It stores host-specific machine code by engine id, not distributable source. Its write-to-temporary-then-rename pattern is followed. |
| Offline image mirror (INF-04) | `benchmarks/wlk/image_mirror.py`, `images/mirror.py` | No. It installs a fixed list of pinned files and has no versions. The same rule is followed: check size and digest before use. |

No code in the tree publishes, lists, resolves or yanks an RL environment.

## References followed

- **Cargo's sparse registry index** ("Registry Index" chapter of the Cargo book): one file per package at a path computed from its name (`1/a`, `2/ab`, `3/a/abc`, `ab/cd/abcd`), one JSON object per line per version, a `config.json` at the root, a checksum per version, and a `yanked` flag instead of deletion. A client needs only `GET` on known paths, so the directory can be served by any static file server.
- **OCI image layout**: blobs at `blobs/sha256/<hex>`, named by the digest of their exact bytes.

These were followed from knowledge of the formats. No network was used.

## Where the code goes

The task suggested `vendor/wasmer-next/wlk/crates/env-registry`. That does not fit this tree: `wlk/` is a sealed workspace whose crates may not depend on the engine (`wlk/scripts/check-engine-free.py`), and `docs/architecture/overview.md` says package and registry handling stays outside the kernel. This crate needs `wasmer-package` and `wasmer-world`, so it goes beside the world crate, at `vendor/wasmer-next/lib/sdk/env-registry` (`wasmer-env-registry`). The only shared files touched are the root `Cargo.toml` member list and `Cargo.lock`.

## Design

**Manifest.** The author writes `environment.toml`: name, version, description, modules (name to file), entry point, optional verifier (module and export), observation and action space, required capabilities, seed policy, and page and fuel limits. Packing replaces each file with the SHA-256 of its Wasm bytes and stores the result as `environment.json` in the package's `metadata` volume. One generic type covers both forms. Unknown keys are refused.

**Package.** One `.webc` holds the manifest and all modules as atoms. WAT is converted to Wasm. All timestamps are fixed, so the same input gives the same bytes and the same digest.

**Registry directory.**

```text
config.json                 {"v":1}
index/ab/cd/<name>          one JSON line per version
blobs/sha256/<hex>          the .webc
.lock                       writers only
```

An index line is `{"name","version","digest","size","yanked"}`. `digest` is the SHA-256 of the whole `.webc`, which contains the manifest and every module, so one signature over it (SEC-21) would cover everything. Signing is not built here.

**Publish.** Take an exclusive lock on `.lock` (`std::fs::File::lock`, no new dependency), re-read the index file, refuse a version that already exists (yanked or not), write the blob, then the index file. Both are written to a temporary file, synced and renamed. A crash can leave an unused blob but never an index line without its blob. Readers take no lock.

**Resolve.** Highest version matching a `semver::VersionReq`. A yanked version is returned only for an exact `=x.y.z`.

**Load.** Read the blob once, compare size and SHA-256, and decode those same bytes, so a later change to the file cannot slip in between check and use. Then check that the manifest's name and version match the index line and that every module matches its manifest digest, with no unlisted modules.

**World.** Compile the environment and its verifier as two separate programs, so the agent's memory never holds grading code or answers (domain chapter 06, split-memory verifiers). A world grants no capabilities, so an environment that requires any is refused.

## Alternatives rejected

1. **Memory-map the blob.** Cheaper for big packages, but another process could change the file after it was hashed.
2. **One index file for all names.** Every publish would rewrite it and every HTTP client would fetch all of it.
3. **SQLite index.** Good locking, but it cannot be served as static files.
4. **`wasmer.toml` as the author's file.** It has no field for spaces, seeds or verifiers, so authors would need two files that repeat name and version.

## Blast-radius hypothesis

Additive: a new crate that nothing depends on. The risks are in the registry's own correctness (torn or lost index updates, trusting a changed blob, path tricks in names) and in hashing cost on load, which Gate 3 measures.
