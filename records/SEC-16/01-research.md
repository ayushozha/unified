# SEC-16 · Security auditing: automated fuzzing and an external audit checklist

## Problem

SEC-16 asks us to assess runtime isolation and vulnerabilities independently. The register row is "Partially Implemented". Its only evidence is the 25-attack exploit suite in `benchmarks/rl-bench/bench3_stability_and_cheating.py`. That suite tests a running guest. It never feeds hostile bytes to the many binary formats this lab added to the engine. Those formats are where a host-side memory, panic or allocation bug is most likely, because each one is read from disk, from another worker or from a tenant.

This sub-feature adds coverage-guided fuzzing for the highest-risk parsers, fixes whatever it finds, and writes a plain-English checklist for an outside auditor.

## Base

Branch `feat/sec-16-fuzzing-audit`, stacked on `feat/sec-22-linux-outer-jail` at `a6343c5e` (SEC-22 committed, 148/276 Validated).

## Inventory of parsers that read untrusted or semi-trusted bytes

"Untrusted" means the bytes can come from a tenant, another worker or a shared disk. Every format below ends in an unkeyed BLAKE3 or SHA-256 digest unless noted. **An unkeyed digest only detects accidental corruption.** Anyone who can write the file can recompute it. So the structure behind the digest must be safe on its own. The fuzz harnesses recompute the digest for exactly this reason.

| Format | Entry point (file : line on base) | Trust boundary | Notes from reading the code |
| --- | --- | --- | --- |
| `.wchk` world checkpoint (CHK-13/15/19, ENG-08) | `WorldCheckpointArchive::from_bytes` and `from_bytes_with_metadata_limit` (`lib/engine/src/entities/world_checkpoint.rs:387`), then `restore` (`:679`) | Disk, network transfer, other workers | `from_bytes` passes `usize::MAX` as the metadata limit. `restore` then calls `decompress_bytes` with a length taken from the file. |
| `.wdlt` incremental delta (CHK-14) | `IncrementalWorldDelta::from_bytes` (`:1007`), `apply_to_parent` (`:1230`) | Same as `.wchk` | `apply_to_parent` needs a live parent slot; only the parser is fuzzed here. |
| Checkpoint compression | `decompress_bytes` (`:1765`), hand-written `lz4_decompress_block` (`:1947`), zlib through `flate2` | Inside `.wchk`, `.wdlt`, DAG packs, `.wbnd` | Both LZ4 and zlib call `Vec::with_capacity(expected_len)` with a length from the file, before any byte is decoded. |
| `InstanceGroupSnapshot` encoding | `decode_instance_group` (`:1650`) | Inside `.wchk` and DAG nodes | Counts are checked against remaining bytes before allocating. |
| `COWVFS01` overlay VFS persistence (CHK-21) | `CowOverlayVfs::decode` (`lib/engine/src/entities/cow_vfs.rs:2412`) | Inside checkpoints and Python slot contexts | Rebuilds inodes, namespace entries and open descriptors. |
| `WSNAPENC` encrypted envelope (SEC-14) | `EncryptedSnapshotEnvelope::decrypt` (`artifact_cache_and_dag.rs:264`) | Tenant storage | Keyed BLAKE3 MAC checked first. Header parsing after the MAC is only reachable by a key holder. |
| `WCHKBUN1` portable worker bundle (CHK-16) | `PortableWorkerBundle::from_bytes` (`:1320`) and `CheckpointDagStore::import_portable_bundle` (`:1928`) | Another worker | `import_portable_bundle` LZ4-decodes every chunk with a length from the bundle (up to 4 GiB each) before checking the chunk hash. |
| `WDAGNOD1` DAG node manifest (CHK-23) | `DagNodeManifest::decode_authenticated` (`:1106`) | Disk | Private method. |
| `WDAGPAK1` DAG pack | `CheckpointDagStore::read_pack_entries` (`:1617`) | Disk | Reads straight from a file. Pre-allocates up to 1,048,592 entries. |
| `WL1B` page-directory bucket | `decode_l1_dir_bucket` (`:2241`) | Inside DAG packs | Small and strict. |
| `WLKR\x01` recording tape (DET-05, DET-08 socket frames, DET-11 host callbacks) | `wlk_record::decode` (`vendor/wasmer-next/wlk/crates/record/src/lib.rs:231`), `CallbackReplay::new`, `network::SocketReplay::new` | Saved traces shared for replay | bincode 2 with explicit limits. SHA-256 trailer. Separate WLK workspace (Rust 1.96). |
| Wasm module bytes | `Module::validate` / `Module::new` (wasmparser) | Tenant | Upstream Wasmer already has wasm-smith targets in `vendor/wasmer-engine/fuzz`. We add a raw-bytes validation target. |
| Compiled artifacts `.wasmu` | `Module::deserialize*` | Must stay trusted | `unsafe` by design. INF-02a already keeps caches private per worker. Not fuzzed: feeding untrusted artifacts is unsupported, and the checklist says so. |
| `PySlotContext` kernel serialization | `benchmarks/omniworld/engine/src/py_vm.rs` | Benchmark code, not shipped engine | Inventoried only. It nests `COWVFS01`, which is fuzzed. |
| Artifact cache keys | `ArtifactCacheKey` (`artifact_cache_and_dag.rs:640`) | Derived by the host | A BLAKE3 of module bytes plus engine identity. No parser. |

## How other projects structure fuzzing

- **Wasmtime** keeps a `fuzz/` crate driven by `cargo-fuzz` (libFuzzer). Targets use the `arbitrary` crate and `wasm-smith` for structured input, plus differential oracles, and a support crate holds shared generators. OSS-Fuzz builds every target continuously and keeps a separate seed corpus.
- **Wasmer upstream** (vendored here in `vendor/wasmer-engine/fuzz`) has `cargo-fuzz` targets for each compiler, metering, determinism and equivalence, all built on `wasm-smith`.
- **OSS-Fuzz practice** for parsers: one small target per format, seed corpora built from real files, dictionaries for magic numbers, `-rss_limit_mb` and `-timeout` to catch memory blow-ups and hangs, and minimized crash files kept as regression tests.

## Design

- Reuse the existing `vendor/wasmer-engine/fuzz` crate. Add ten targets behind a new `formats` feature so the upstream targets and the workspace build are unchanged. Add no new third-party crates, so `vendor/wasmer-engine/Cargo.lock` does not change.
- Add a hidden `wasmer_engine::fuzzing` module behind a new `fuzzing` feature. It exposes the private decoders (LZ4, zlib, instance groups, DAG manifests, packs, L1 buckets) and helpers that recompute unkeyed digests. It is never compiled in normal builds. The only refactor is moving the DAG pack parser out of a file-reading method into `parse_pack_plain` so it can be called on bytes.
- Add a standalone `vendor/wasmer-next/wlk/fuzz` crate (own workspace, own lock file) for the WLK tape, so the WLK workspace is untouched.
- Properties checked: never panic, exact output length, bounded allocation (`-rss_limit_mb=2048 -malloc_limit_mb=2048`), bounded time (`-timeout=10`), and round trips: decode(encode(decode(x))) == decode(x) for instance groups, COWVFS01, bundles, DAG manifests and tapes. Restored checkpoints are captured again and must restore to the same memory digest. The LZ4 decoder is also compared with an independent reference decoder written in the target from the LZ4 block format description.
- Seed corpora come from the engine's real encoders: an ignored integration test (`lib/engine/tests/sec16_seed_corpus.rs`) builds a two-module world with CoW memory, globals and a function table, then writes real `.wchk`, `.wdlt`, `.wbnd`, DAG node and pack files, VFS images, envelopes and LZ4 streams. A WLK example writes tapes with the real `Recorder`.
- Every crash gets a minimal fix and a regression test that replays the minimized input.

## Pre-code blast-radius hypothesis

- Engine runtime code changes only where a bug is fixed. The `fuzzing` feature is off by default.
- From reading the code I expect allocation findings in `lz4_decompress_block`, the zlib path and bundle import, because they pre-allocate a length read from the file. Fixes should reject impossible lengths before allocating, without changing any valid encoding.
- No ABI or format change is planned. Existing archives must still parse byte for byte.
