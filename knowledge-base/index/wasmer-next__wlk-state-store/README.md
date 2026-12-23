# Crate Index: `wlk-state-store` (`vendor/wasmer-next/wlk/crates/state-store`)

- **Source tree:** `wasmer-next` · **Files:** `4` · **Lines:** `1107` · **Functions:** `45` (`7` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/durable/tests.rs` | 82 | 5 (0) | `panics` | Replace the log's descriptor with a read-only one, so writes fail. |
| `src/durable.rs` | 493 | 17 (1) | `locks` | Single-node store: live state in memory, every change in a flushed log. |
| `src/lib.rs` | 146 | 8 (1) | — | One consistent store for records and ownership. |
| `src/log.rs` | 386 | 15 (5) | — | The log file: a header, then batches. A batch is written only after the one |
