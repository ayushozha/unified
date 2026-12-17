# AGT-17 · Side-effect ledger

Keep irreversible host actions in a host-owned file, never in a rewindable image. Sync the intent before the provider runs. An intent with no outcome after a crash is "in doubt": reconcile it with the provider, never retry it blindly.

- Code: `vendor/wasmer-next/wlk/crates/record/src/ledger.rs` (feature `ledger`, Unix). Hook: `Recorder::external_effect`. Python: `exec_rpc(effects=EffectLedger(path, agent=...).scope(branch=..., first_turn=..., irreversible={...}))`; call `i` of a run uses turn `first_turn + i`.
- Key: `(agent, branch, turn, call_hash)`. `call_hash` equals the AGT-22 cassette `call_key(scope=agent, turn, tool, request)`, so it can be the provider's `Idempotency-Key`. AGT-16 can deduplicate on `(agent, turn, call_hash)` with `SideEffectLedger::lookup`.
- A torn final batch (at most 1 MiB) is trimmed on open. Damage before that, or a complete frame with a wrong chain, is reported and the file is left alone. Deleting the newest unanchored entries looks like a crash: keep a `Head` elsewhere to detect it.
- On macOS, Rust's `File::sync_data` issues `F_FULLFSYNC`; plain `fsync` does not flush the drive cache. One device flush costs about 4.2 ms on this M3 Max, so one durable writer cannot beat about 4.2 ms on this disk (ours measured 1.7% above the raw floor); concurrent writers share flushes. Open flushes once so entries a killed writer left in the OS cache are durable before they are reported.

[Measured results](../../records/AGT-17/02-experiment-and-benchmark.json).
