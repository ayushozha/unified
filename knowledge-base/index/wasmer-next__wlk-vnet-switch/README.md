# Crate Index: `wlk-vnet-switch` (`vendor/wasmer-next/wlk/crates/vnet-switch`)

- **Source tree:** `wasmer-next` · **Files:** `4` · **Lines:** `985` · **Functions:** `63` (`14` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/checkpoint.rs` | 151 | 7 (4) | — | Rewind in-flight data on an isolated switch without replacing endpoints. |
| `src/datagram.rs` | 240 | 15 (4) | `locks`, `panics` | — |
| `src/lib.rs` | 380 | 19 (4) | `locks`, `panics` | In-runtime socket switch. Each port owns one unicast address; Machines retain their |
| `src/stream.rs` | 214 | 22 (2) | `locks`, `panics` | — |
