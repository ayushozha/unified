# AGT-17 · Side-effect ledger for actions that cannot be rewound

## Problem

Worlds can be snapshotted, forked and rewound. An email that was sent or a payment that was made cannot. The runtime needs a durable, append-only, tamper-evident record of every irreversible external action, tied to the agent, branch and turn that caused it. The record must survive rewind, fork and a process crash, so that recovery and audit can tell what really happened outside the sandbox.

Spec line (`SPECIFICATION.md` AGT-17): "Record external actions that cannot be rewound." Register note: "Append irreversible external calls to tamper-evident side-effect ledger." Status before this work: Not Implemented, no code.

Scope boundary: AGT-22 (HTTP cassette proxy) and AGT-21 (hibernation) are other agents' work. This change does not intercept HTTP and does not replay requests. It builds the ledger, its file format, crash-safe append, verification, inclusion proofs and the hook where a host tool call declares itself irreversible. AGT-16 (dedupe by agent, turn, call hash) and AGT-22 can look entries up by key later.

## What already exists (checked on base `56c0e45f`)

I searched the tree (`grep -rn "ledger\|side.effect\|irreversible"`), the knowledge base, local branches and logs (`git log --all | grep -i "AGT-1[67]\|ledger"`).

| Code | What it does | Why it is not enough |
| --- | --- | --- |
| `vendor/wasmer-next/wlk/crates/record/src/callback.rs::Recorder::external_lookup` (DET-11) | Appends `HostCall` (SHA-256 of request) then `HostReply`; a dropped future records `Cancelled`. `CallbackReplay::{start,finish}` replays results with no provider call. | The tape is in memory and belongs to one run. It is exported whole with one SHA-256 trailer. A crash loses it. Rewinding a world and replaying the tape is correct for the guest, but nothing durable says the provider already ran. |
| `wlk/crates/record/src/lib.rs::{Recorder, decode}` (DET-05) | Bounded bincode event tape, `pending` counter, whole-tape digest. | Same: no per-entry durability, no per-entry proof, no file. Reuse: bincode encoding and SHA-256 dependency. |
| `lib/sdk/rl-python/src/commands/rpc.rs::Exchange::pump` (RL-23) | The real guest tool path. Calls `external_lookup` for each live tool call. | Has no notion of an irreversible tool. This is where a future Python option would attach the ledger. |
| `lib/sdk/world/src/budget.rs::AgentBudget` (AGT-19) | Host-owned `Arc<Mutex<_>>` shared by every fork, outside rewindable memory. | Right ownership pattern (reused here), but it holds counters in memory only. |
| `benchmarks/omniworld/omniworld_core.py` audit JSONL + `chronolab_ledger.py` (FIN-14, RL-12b) | Guest-side SQLite double-entry journal with immutable triggers. | Lives inside the guest world, so rewind removes it by design. No hash chain, no proofs. |
| `vendor/wasmer-engine` CHK-23 `CheckpointDagStore` | BLAKE3 Merkle buckets over memory pages. | Content-addressed snapshot store, not an ordered log. The WLK workspace does not depend on BLAKE3; it already depends on `sha2`. |
| `feat/agt-16-idempotent-tools` (research commit `de51caee` only) | Plans a host SQLite reservation keyed by agent, turn, operation and a length-framed call digest. | No code yet. My key layout follows the same fields so AGT-16 can use ledger entries. |

## How well-maintained projects solve this

- **Certificate Transparency (RFC 6962 / RFC 9162), Trillian and Tessera, sigstore Rekor.** Append-only Merkle tree. Leaf hash `H(0x00 || leaf)`, node hash `H(0x01 || left || right)`. A signed tree head (size, root) is the checkpoint clients keep. Inclusion proofs are `O(log n)` hashes. I follow RFC 9162 section 2.1 exactly so a standard CT verifier can check our proofs.
- **immudb.** Per-transaction hash chain plus a Merkle tree over transactions; clients keep the last verified state and check consistency. Go's `File.Sync` on macOS issues `F_FULLFSYNC`.
- **Amazon QLDB journal.** Hash-chained, Merkle-digest journal with "digest" anchors and proofs. Service is being retired (end of support 2025), cloud only, so not measured.
- **Temporal event history.** Durable, ordered event list per workflow, written before a side effect is acknowledged; activities have "scheduled / started / completed" events so recovery knows which calls may be in doubt. No hash chain or proof. I copy the two-phase idea: an `Intent` entry is synced before the provider runs and an `Outcome` entry after.
- **SQLite WAL and write-ahead logs generally (PostgreSQL WAL, LevelDB/RocksDB log format).** Frame header with length and checksum; on open, scan forward and drop a torn tail at the first bad frame. RocksDB's `kTolerateCorruptedTailRecords` mode is the pattern I use: only an invalid *suffix* is trimmed; a bad frame followed by good frames is corruption, not a torn write.
- **Group commit (PostgreSQL `commit_delay`, InnoDB binlog group commit).** Concurrent appenders share one flush. One leader writes the batch and syncs; followers wait on a condition variable.
- **macOS durability.** `fsync` does not flush the drive cache on macOS; `fcntl(F_FULLFSYNC)` does (Apple `fsync(2)` man page; SQLite's `PRAGMA fullfsync`). I offer both and say which one each benchmark used.

## Design chosen

New module `wlk_record::ledger` behind a `ledger` cargo feature (adds only `libc`, already in the WLK workspace). No new third-party crate.

1. **File format.** 8-byte magic `WLKL\x01\0\0\0`, then frames: `u32 length | bincode payload | 32-byte chain`. `chain_i = HMAC-SHA256(key, chain_{i-1} || payload)` when the host supplies a key, else `SHA-256(chain_{i-1} || payload)`. The key never reaches the guest. HMAC is written with the existing `sha2` crate per RFC 2104.
2. **Records.** `Intent { seq, key, tool, request_hash, unix_nanos }` and `Outcome { seq, intent, status, reply_hash, unix_nanos }`. `EffectKey { agent, branch, turn, call_hash }`, where `call_hash = SHA-256(len(tool) || tool || len(request) || request)`. That is AGT-16's triple plus the branch.
3. **Merkle tree.** RFC 9162 leaf and node hashes over every payload, held in memory as complete power-of-two subtrees (about `2n` hashes). `head()` returns `{size, root, chain}`. `prove(seq)` returns an inclusion path; `verify_inclusion` is a free function.
4. **Crash-safe append with group commit.** Appends are serialized by one mutex. Frames go into a pending buffer; the first waiter becomes leader, writes the whole buffer with one `write_all` and one sync (`F_FULLFSYNC`, `fsync`, or none), then wakes the others. An append returns only after its own bytes are synced. A write or sync error poisons the ledger; reopen to recover.
5. **Open and recovery.** Exclusive `flock` (one writer process). Scan from the start, recompute chain and tree. An invalid suffix is a torn tail: `open` truncates it, syncs, and reports the dropped bytes. A bad frame followed by a valid one is reported as tampering and the file is not modified. `verify_file` is a read-only audit that reports both. Truncation of acknowledged entries is only detectable against a head the caller saved (as with a CT signed tree head); this is documented.
6. **Rewind and fork.** The ledger is host-owned (`Arc`, like `AgentBudget`), outside every image. Appending an `EffectKey` that is already present returns the existing entry (`Recorded::Existing`) instead of a second record, so a replay after rewind cannot duplicate. A fork uses a different branch value and gets its own entries. `in_doubt()` lists intents with no outcome after a crash; the host must reconcile them, never blindly retry.
7. **Hook.** `Recorder::external_effect(ledger, key, task, name, request, invoke)`: write and sync the intent, run `external_lookup` (so the DET-11 tape still records it), then write and sync the outcome. An existing key returns `EffectError::AlreadyRecorded` without calling the provider. A failure after dispatch returns the reply and is never retried, matching `CallbackError::AfterCall`.

Alternatives rejected: SQLite inside the record crate (new dependency, no proofs, slower verify); a pure hash chain (proof of one entry needs every later entry); BLAKE3 (new WLK dependency; entries are under 300 bytes, where hardware SHA-256 on M3 is as fast); a separate head file (it can be rewritten with the log, so it adds no tamper evidence).

## Expected blast radius

- Additive module and feature in `wlk-record`; default builds are unchanged. No change to the tape format, `Event`, `Error` or existing public functions.
- One dev-dependency on `wlk-record` from `lib/sdk/world` for an end-to-end rewind and fork test. No runtime dependency added to the SDK.
- No engine, VM, compiler or WASIX ABI change. Hot path: only callers that opt in pay the sync cost.
- Platform: `F_FULLFSYNC` is macOS-only; Linux uses `fdatasync`. `flock` is Unix; the feature is Unix-only.
- Revert: one merge commit, `git revert -m 1 <merge>`.
