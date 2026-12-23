# Crate Index: `wlk-rollout-receipt` (`vendor/wasmer-next/wlk/crates/rollout-receipt`)

- **Source tree:** `wasmer-next` · **Files:** `4` · **Lines:** `770` · **Functions:** `35` (`16` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/envelope.rs` | 148 | 9 (7) | — | DSSE v1 envelopes with exactly one Ed25519 signature. |
| `src/lib.rs` | 215 | 8 (6) | — | Signed receipts for deterministic rollouts. |
| `src/tests.rs` | 259 | 12 (0) | `panics` | RFC 8032 section 7.1: private key, public key, message, signature. |
| `src/wire.rs` | 148 | 6 (3) | `panics` | The signed payload: an in-toto Statement v1 with one fixed JSON form. |
