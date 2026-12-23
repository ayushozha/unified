# CTL-04 · Research: one metadata and state store

## Problem

World records, checkpoint indexes and ownership live in per-process memory and ad hoc files today. A pool with more than one worker, a migration or a bill needs one place that answers three questions correctly, also after a crash:

1. What is the current record for this key, and has it changed since I read it?
2. Who owns this world right now?
3. Is this write coming from the current owner, or from one that stalled and lost its lease?

## What exists (checked on base `3716e2d6`)

I searched for `sync_all`, `sync_data`, `F_FULLFSYNC`, `rename`, `lease`, `fencing` and `compare and swap` in `vendor/wasmer-next/wlk/crates`, `vendor/wasmer-next/lib`, `vendor/wasmer-engine/lib` and `benchmarks`. I also searched every `Cargo.lock` in the repo for an embedded database (`rusqlite`, `libsqlite3-sys`, `redb`, `sled`, `rocksdb`, `heed`, `fjall`, `sqlx`). None is a dependency anywhere.

| Code | What it does | Fit |
| --- | --- | --- |
| `wlk/crates/record/src/ledger.rs` (AGT-17) | Append-only effect log with group commit, `SyncPolicy`, `sync` and `sync_parent` | It has no update, delete, compare-and-swap or lease, and it can never shrink. Its flush helpers are exactly what this needs, so they are reused. |
| `wasmer-engine/lib/engine/src/entities/world_hibernation.rs` (AGT-21) | Writes one immutable world image: temporary file, flush, rename, flush directory | The same pattern is used here for compaction. It is a blob, not an index. |
| `wasmer_rl/cassette.py` (AGT-22) | Python append-only HTTP cassette | One run's replay data, not shared state. |
| `CheckpointDagStore` (CHK-23) | Content-addressed snapshot pages in memory | Holds page contents. Its index is the kind of record this store should keep. |
| `lib/napi/src/budget.rs` leases | Memory budget loans | Unrelated use of the word. |

Nothing persists mutable records or ownership.

## How established systems do it

These points are from knowledge of the projects, not from a fresh reading of their source.

- **etcd and Kubernetes.** One store-wide revision grows on every commit. A key's `mod_revision` (Kubernetes `resourceVersion`) is compared at write time, and a mismatch is a conflict (HTTP 409). `Txn` applies several puts atomically. The revision at which a lock was taken is used as its fencing token. Lease renewals are not written to disk; after a restart or a leader change every lease gets its full time again (`Lessor.Promote`). The write-ahead log treats a damaged final entry as torn only when a 512-byte sector of it is all zero, otherwise it reports corruption (`isTornEntry`).
- **FoundationDB.** Transactions take a read version, check conflicts at commit, and get a strictly increasing commit version. The versionstamp plays the fencing token's part.
- **Martin Kleppmann, "How to do distributed locking".** A lease alone is not safe when its holder pauses. The storage itself must refuse a write that carries an old token.
- **SQLite, PostgreSQL, LevelDB.** Write-ahead log with checksums, group commit, and a compacted copy put in place by an atomic rename.

## Options

1. **SQLite through `rusqlite`.** Mature, and it would work. But it would be the first C database in this runtime's lockfile, it needs a table layout for leases and tokens on top, and each writer pays its own flush because WAL mode does not share a flush between connections. Rejected as the engine, used as the benchmark baseline.
2. **`redb`, `sled` or `fjall`.** A new third-party storage engine for a data set that fits in memory (thousands to a million small records). Rejected.
3. **Append-only log with a checksum per batch, live records in memory (chosen).** No new third-party dependency (`bincode` and `sha2` are already in the WLK workspace), it reuses the ledger's flush code, and group commit lets concurrent writers share a flush.

## Design

New crate `wlk-state-store` in `vendor/wasmer-next/wlk/crates/state-store`.

**`StateStore` trait** (what callers use):

- `get`, and `list` by kind and name prefix, in pages.
- `commit(writes, lease)` applies all writes or none. Every write names the version it expects, or that the key must not exist. There is no blind write.
- `acquire`, `renew` and `release` for a lease on a key.
- Versions and fencing tokens come from one store-wide counter that only grows, so a deleted and recreated key never repeats a version.
- A key under a live lease can be written only by presenting that lease. The rule is in the store, so a caller cannot forget it.
- `InDoubt` means the outcome is unknown. A local flush failure and a lost network reply need the same handling, so callers written now will not change for a distributed backend. The trait blocks, takes no paths and never exposes local time. No distributed backend is built here.
- Values are opaque bytes under a kind and a name. World semantics belong to CTL-01.

**`DurableStore`** (one node, one directory):

- `LOCK` holds an exclusive file lock, so one process has the store open. `state.log` holds the data.
- The log starts with a header that records how many bytes were complete when the file was put in place. Batches follow. Each has a length, an index, the store revision, a SHA-256 of its payload and a SHA-256 of its header.
- **Flush discipline.** A commit returns only after its batch is written and flushed. With `SyncPolicy::Full` that is `File::sync_data`, which is `F_FULLFSYNC` on macOS and `fdatasync` on Linux. Batch N+1 is written only after batch N is flushed, so a crash can damage only the last batch.
- **Reads** see only flushed state and never wait for a flush. A commit that touches a key still being flushed waits for that flush, then checks.
- **Recovery.** A final batch that is cut short, or has an all-zero sector (etcd's rule), is torn and is trimmed and reported. Anything else is refused and the file is left alone: damage before the last batch, damage inside the compacted part, an index gap, or a complete batch with a wrong checksum.
- **Compaction.** When the log has outgrown its compacted part, the live state goes to a temporary file, which is flushed and renamed over the log, and then the directory is flushed.
- **Leases.** Acquire and release are durable. Renew changes only the in-memory deadline. On open, every lease gets its full time again. A lease can therefore last longer than asked after a restart, but never end early, and no wall clock is involved.
- A failed write or flush closes the store until it is reopened. The state on disk is unknown after a failed `fsync`, so retrying it is not safe.

## Change to an existing file

`ledger::sync` and `ledger::sync_parent` become `pub`. Nothing else in the ledger changes. Pulling its group-commit loop into a shared type was considered and rejected here: the ledger's loop is tied to its hash chain, and it is a finished, validated feature.

## Expected blast radius

Additive: a new crate nobody depends on yet. The risks are in correctness (crash recovery and fencing), which the tests target, and in the pause while compaction copies the live state.
