# Knowledge Base & Sub-Feature Changelog

Chronological log of baseline imports, repository audits, and merged atomic sub-feature PRs in `ayushozha/unified`.

| Date (UTC) | PR / Commit | Capability ID(s) | Summary & Measured Evidence |
| --- | --- | --- | --- |
| 2026-12-16 | `main` baseline | All (`276` capabilities, `18` benchmarks) | Initialized isolated `ayushozha/unified` monorepo; vendored `wasmer-engine` (`17118add9a`) + `wasmer-next` (`c460f4a6c5`); imported `Forge-1M`, `RL-Bench`, and `OmniWorld` Phase 1 baselines; authored 3-layer agent memory, JSON schemas, generated crate/function index, and 276-capability 5-status repository gap audit. |
| 2026-12-16 | PR #1 (`feat/chk-02-internal-globals`) | `CHK-02` (`Needs Fixing -> Validated`), `LNG-17` (`Needs Fixing -> Partially Implemented`) | Added per-`Instance` `MutableGlobalsSnapshot`, `snapshot_mutable_globals` (`1.46 µs` p50), and `restore_mutable_globals` (`41 ns` p50) with `FuncRef` dangling-pointer protection; removed binary patching from `OmniWorld` and validated `32.54 µs` p50 CoW rewind, `100%` 1,000-step SHA-256 parity, and `266,847 worlds/s` CoW fork across `4,096` live CPython 3.13 + SQLite 3.53 worlds on 100% unmodified `python313.wasm` (`sha256=3fc48792...`). |
