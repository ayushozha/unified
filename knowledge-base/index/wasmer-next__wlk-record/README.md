# Crate Index: `wlk-record` (`vendor/wasmer-next/wlk/crates/record`)

- **Source tree:** `wasmer-next` · **Files:** `10` · **Lines:** `3193` · **Functions:** `125` (`37` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/callback.rs` | 156 | 8 (6) | — | Record an explicitly authorized host call or replay a recorded result. |
| `src/ledger/tests.rs` | 508 | 19 (0) | `panics` | — |
| `src/ledger.rs` | 1016 | 43 (15) | `unsafe`, `locks` | Durable, append-only record of host actions that a rewind cannot undo. |
| `src/lib.rs` | 303 | 8 (4) | `locks` | Opt-in, per-machine syscall and trajectory recording. Place a [`Recorder`] |
| `src/network/codec.rs` | 77 | 5 (2) | — | Lossless socket addresses and length-bounded guest control messages. |
| `src/network/tests.rs` | 307 | 9 (0) | `panics` | — |
| `src/network.rs` | 344 | 13 (9) | — | Explicit data-plane recording for connected TCP streams and UDP sockets. |
| `src/operation.rs` | 87 | 2 (1) | — | Register-level operation identifiers and exact syscall outcomes. |
| `src/tests/callbacks.rs` | 150 | 4 (0) | `panics` | — |
| `src/tests.rs` | 245 | 14 (0) | `panics` | — |
