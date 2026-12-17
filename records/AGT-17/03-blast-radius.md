# AGT-17 · Side-effect ledger

A durable, append-only, hash-chained file records each irreversible host call before it runs and its outcome after. Entries survive rewind, fork and kill -9.

| Area | Status | Finding | Verification |
| --- | --- | --- | --- |
| Memory and mmu safety | SAFE | The ledger is a host file plus an in-memory index; nothing maps guest memory. Open and audit stream the file in 1 MiB windows. The index keeps every leaf hash and key id in memory: about 230 bytes per entry (ri_phys_footprint and RSS both measured). | 1,000,000-entry ledger opened: ri_phys_footprint 231,260,760 bytes, RSS 231,931,904 bytes. A ledger over 2 read windows reopened and trimmed exactly. Decoding is bounded at 4 KiB per record; all guest-derived input goes through Result, no unwrap or panic. |
| Determinism and branch isolation | SAFE | Entries are keyed by agent, branch, turn and call hash, live outside the rewindable image, and are never removed. Replay reads the DET-11 tape and never reaches the ledger or provider. Timestamps are informational and excluded from keys. | Real wasmer-world counter guest: rewind + replay leaves the head unchanged; live re-run after rewind returns AlreadyRecorded with no provider call; a fork adds only its own entries. |
| Security and escape surface | MITIGATED | Any edited byte is detected. Without a key an attacker who can rewrite the whole file can recompute the chain; with an HMAC key they cannot. Deleting the newest unanchored batch (at most 1 MiB) looks like a crash, so hosts must keep a signed Head elsewhere. One writer per file via an exclusive lock. | Every single-byte flip of keyless and keyed files detected; a damaged older region is reported, not trimmed; a second writer gets Locked. EC-113 documents the truncation limit. |
| Cross platform parity | MITIGATED | Unix only (feature-gated). Full sync uses File::sync_data, which is F_FULLFSYNC on Apple and fdatasync on Linux; Os uses fsync. Windows is not compiled. | macOS arm64 verified. Linux x86_64 and arm64 not tested in this session. |
| Compiler tier compatibility | SAFE | No compiler or codegen change; the hook sits in the host recorder. | wasmer-world test runs under the default Cranelift tier. No tier-specific code. |
| Api and abi stability | SAFE | Additive only: new optional `ledger` feature and module in wlk-record, a new Recorder::external_effect method, a dev-dependency in wasmer-world. No C API, WASIX ABI or existing signature changed. On-disk format starts with magic WLKL v1. | wlk-record tests without the feature (11) and wasmer-world tests (15 + 1 + 4) pass unchanged. |
| Hot path latency impact | SAFE | Only host calls that opt in pay the cost. external_lookup is untouched. An opted-in call costs one device flush at full sync (intent); the outcome rides on the next flush. | external_effect p50 vs external_lookup: none 5.7 us vs 0.25 us, os 29 us vs 0.21 us, full 4.65 ms vs 0.13 us. Measured on a contended machine (load 37-48). |
| Clean revertability | SAFE | All code is new files plus a feature flag and one module line; knowledge-base edits are additive. | The full branch diff applied in reverse in a spare git index produced the base tree 6ac0b35d exactly. |

## Measured against the market

Measured on a shared, heavily loaded M3 Max (load average 10 to 220 across the session). Full numbers, durability settings and load per row are in `02-experiment-and-benchmark.json`.

- **Wins:** throughput with 16 and 64 writers at full sync (6,420/s vs JSONL 195, SQLite 144, immudb 2,524), verifying 100k entries (75 ms vs 242 ms to 23 s), proof size (592 B vs 1,856 B for immudb and megabytes for chains), storage (141 B/entry vs 349 to 1,126), recovery after kill -9 (59 ms vs 105 to 490 ms).
- **Tie (not a win):** one writer at full sync. Median of 5 interleaved rounds: ours 4.64 ms, JSONL 4.59 ms, SQLite 4.86 ms. All are bound by the ~4.2 ms F_FULLFSYNC device flush.
- **Loss:** single-writer p99 with plain fsync is worse than the JSONL baseline on this loaded machine.
- **Not measured:** Trillian/Tessera and Rekor (Go module builds need owner approval), Temporal (no tamper evidence; its dev server stores history in SQLite), QLDB (cloud only, discontinued), Linux.

## Revert

`git revert -m 1 <merge_sha>`. The branch diff reversed in a spare index gives the base tree exactly.
