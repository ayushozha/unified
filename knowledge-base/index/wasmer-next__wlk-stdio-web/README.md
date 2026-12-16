# Crate Index: `wlk-stdio-web` (`vendor/wasmer-next/wlk/crates/stdio-web`)

- **Source tree:** `wasmer-next` · **Files:** `3` · **Lines:** `710` · **Functions:** `44` (`15` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/lib.rs` | 100 | 5 (5) | — | Raw browser streams over the shared runtime heap. JS objects stay on the independent |
| `src/queue.rs` | 250 | 18 (10) | `locks`, `panics` | B2 merge point for a coordinator whose JS event loop is elsewhere: publish an atomic |
| `src/tests.rs` | 360 | 21 (0) | `panics` | — |
