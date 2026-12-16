# Crate Index: `wasmer-world` (`vendor/wasmer-next/lib/sdk/world`)

- **Source tree:** `wasmer-next` · **Files:** `8` · **Lines:** `1385` · **Functions:** `68` (`45` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/admission/tests.rs` | 126 | 6 (0) | `panics` | — |
| `src/admission.rs` | 125 | 8 (3) | `unsafe` | Shared limits for outstanding batch work, including queued lanes. |
| `src/batch.rs` | 138 | 8 (6) | — | Maximum number of independent environments in one pool. |
| `src/budget.rs` | 43 | 4 (4) | `locks` | Host-owned spending shared by all attached worlds and their descendants. |
| `src/deadline.rs` | 125 | 7 (4) | `locks` | One sleeping timer per timed executor. Never transfer the Store to a peer. |
| `src/lib.rs` | 560 | 27 (23) | — | Native Wasmer environments with isolated branches and transactional calls. |
| `src/parity.rs` | 124 | 3 (2) | — | Maximum size of a single recorded episode, including its line ending. |
| `src/persistence.rs` | 144 | 5 (3) | — | Save a compressed WCHK archive to a trusted local directory. |
