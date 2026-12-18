# AGT-17 · Side-effect ledger

A durable, append-only, hash-chained file records each irreversible host call before it runs and its outcome after. `exec_rpc(effects=ledger.scope(...))` uses it for real guest tool calls. Entries survive rewind, fork and kill -9.

| Area | Status | Finding | Verification |
| --- | --- | --- | --- |
| Memory and mmu safety | SAFE | The ledger is a host file plus an in-memory index; nothing maps guest memory. Open and audit stream the file in 1 MiB windows. The index keeps every leaf hash and key id in memory: about 230 bytes per entry (ri_phys_footprint and RSS both measured). | 1,000,000-entry ledger opened: ri_phys_footprint 231,260,760 bytes, RSS 231,931,904 bytes. A ledger over 2 read windows reopened and trimmed exactly. Decoding is bounded at 4 KiB per record; all guest-derived input goes through Result, no unwrap or panic. |
| Determinism and branch isolation | SAFE | Entries are keyed by agent, branch, turn and call hash, live outside the rewindable image, and are never removed. Replay reads the DET-11 tape and never reaches the ledger or provider. Timestamps are informational and excluded from keys. | Real wasmer-world counter guest: rewind + replay leaves the head unchanged; live re-run after rewind returns AlreadyRecorded with no provider call; a fork adds only its own entries. Real CPython WASIX guest via exec_rpc: tape replay with effects passes and never reaches the tool or ledger; a live re-run of the same agent/branch/turn returns 'effect already recorded' with no tool call; branch fork-1 records its own entries. |
| Security and escape surface | MITIGATED | Any edited byte is detected. Without a key an attacker who can rewrite the whole file can recompute the chain; with an HMAC key they cannot. Deleting the newest unanchored batch (at most 1 MiB) looks like a crash, so hosts must keep a signed Head elsewhere. One writer per file via an exclusive lock. exec_rpc accepts only an EffectScope object from EffectLedger.scope; anything else is a ValueError. Agent and branch names are bounded; irreversible tool names must be valid tool names. | Every single-byte flip of keyless and keyed files detected; a damaged older region is reported, not trimmed; a second writer gets Locked. EC-113 documents the truncation limit. |
| Cross platform parity | MITIGATED | Unix only (cfg(unix) in wlk-record and rl-python). On other hosts the Python names are None and exec_rpc(effects=...) raises NotImplementedError. Full sync uses File::sync_data (F_FULLFSYNC on Apple, fdatasync on Linux); Os uses fsync. | macOS arm64 verified. Linux x86_64 and arm64 not tested in this session. |
| Compiler tier compatibility | SAFE | No compiler or codegen change; the hook sits in the host recorder. | wasmer-world test runs under the default Cranelift tier. No tier-specific code. |
| Api and abi stability | SAFE | Additive only: optional ledger feature in wlk-record, new EffectLedger/EffectScope Python classes and an optional effects= keyword on exec_rpc. Without effects, exec_rpc takes the unchanged external_lookup path. No C API or WASIX ABI change. call_hash changed from the first pass (unreleased) to match the AGT-22 cassette key. | wlk-record tests without the feature (11), wasmer-world tests, and the full rl-python pytest suite pass; test_launch_without_a_ledger_is_unchanged covers the default path. |
| Hot path latency impact | SAFE | Only tools named in a scope pay. On the real exec_rpc path a guest round trip costs about 5.6 ms; the ledger adds one F_FULLFSYNC per irreversible call at full durability and tens of microseconds with plain fsync. Open now flushes once. | exec_rpc, 32 calls per run, 40 interleaved runs, load [92.6, 88.8, 69.5]: run p50 179.958 ms without a ledger, 181.817 ms with plain fsync (+58.1 us per call), 337.618 ms at full sync (+4926.9 us per call, against a raw F_FULLFSYNC of 4.204 ms). |
| Clean revertability | SAFE | All code is new files plus a feature flag and one module line; knowledge-base edits are additive. | Re-checked at the end of pass 2: the full branch diff reversed in a spare git index gives the base tree 6ac0b35d. |

## Measured against the market

The machine was shared and heavily loaded (1-minute load 58 to 150 during pass 2). Every row in `02-experiment-and-benchmark.json` lists its own load and durability setting.

- **One writer, full sync:** ours 4.274 ms, JSONL 4.411 ms, SQLite 4.686 ms, immudb 19.9 ms. The raw F_FULLFSYNC floor on this disk is 4.204 ms. Ours is 1.7% above it. This is a tie at the hardware bound, not a software win.
- **What would beat that floor:** a device with power-loss-protected write cache, persistent memory, or replicated acknowledgement. Weaker sync is not used for this claim.
- **Wins:** plain-fsync latency at p50/p95/p99, throughput with 1/16/64 writers, verify, proof size and time, storage, and recovery after kill -9 (now including one flush on open).
- **Single-writer fsync tail (pass 1 reported 718 us p99):** did not reproduce. Before/after the buffer swap, p99 was 59.5 / 51.0 us against JSONL 55.4 us. 64-writer throughput was unchanged (6866.1 vs 6759.3 /s).
- **Not measured:** Trillian/Tessera and Rekor (Go module builds need owner approval), Temporal (no tamper evidence; history in SQLite), QLDB (cloud only, discontinued), Linux.

## Revert

`git revert -m 1 <merge_sha>`. The branch diff reversed in a spare index gives the base tree exactly.
