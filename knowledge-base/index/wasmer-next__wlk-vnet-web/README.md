# Crate Index: `wlk-vnet-web` (`vendor/wasmer-next/wlk/crates/vnet-web`)

- **Source tree:** `wasmer-next` · **Files:** `10` · **Lines:** `7985` · **Functions:** `217` (`53` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/backend.rs` | 1017 | 62 (18) | `locks`, `panics` | Payload and object limits apply across task workers. Each endpoint has bounded incoming |
| `src/codec.rs` | 535 | 8 (3) | `panics` | Classic virtual-net websocket wire subset, using bincode's legacy fixed-width format. |
| `src/datagram.rs` | 179 | 6 (6) | `panics` | Source-only relay UDP uses the SAME admitted flow and its existing outgoing FIFO. |
| `src/driver.rs` | 3776 | 43 (3) | `locks`, `panics` | — |
| `src/endpoints.rs` | 1581 | 66 (9) | `locks`, `panics` | Opt-in endpoint resources on the existing WebBackend driver and socket IDs. |
| `src/lib.rs` | 25 | 0 (0) | — | Browser socket backend with bounded shared Rust queues and a worker-local I/O driver. |
| `src/options.rs` | 128 | 5 (5) | — | One owned option batch on an existing socket flow, driven by Driver receipts. |
| `src/provider.rs` | 190 | 5 (3) | `panics` | One serialized provider transaction, including all advertised readbacks and publication. |
| `src/publication.rs` | 40 | 2 (2) | `locks`, `panics` | — |
| `src/transport.rs` | 514 | 20 (4) | — | Worker-local transport boundary. Implementations must bound their own JS/WebSocket queues. |
