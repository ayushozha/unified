# Crate Index: `wasmer-inference-bridge` (`vendor/wasmer-next/lib/inference-bridge`)

- **Source tree:** `wasmer-next` · **Files:** `5` · **Lines:** `1161` · **Functions:** `53` (`25` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/dispatch.rs` | 467 | 17 (4) | `locks` | The queue of parked requests and the HTTP calls that answer them. |
| `src/lib.rs` | 84 | 2 (1) | `locks` | Why a world got no answer. Members of one shared call can receive the same error. |
| `src/request.rs` | 206 | 12 (7) | `panics` | What a world asks, and the JSON body for one or more worlds. |
| `src/ticket.rs` | 253 | 15 (8) | `locks` | The world's side of a parked request. |
| `src/wire.rs` | 151 | 7 (5) | `panics` | Server-sent events, answer chunks and retry headers. |
