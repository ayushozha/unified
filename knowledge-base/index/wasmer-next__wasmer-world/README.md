# Crate Index: `wasmer-world` (`vendor/wasmer-next/lib/sdk/world`)

- **Source tree:** `wasmer-next` · **Files:** `15` · **Lines:** `2858` · **Functions:** `134` (`67` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/admission/priority/tests/measure.rs` | 97 | 1 (0) | `panics` | — |
| `src/admission/priority/tests.rs` | 154 | 8 (0) | `panics` | — |
| `src/admission/priority.rs` | 149 | 9 (5) | `locks` | Caller-side wait queues. The lock covers selection, permit changes and wakeups. |
| `src/admission/tests.rs` | 126 | 6 (0) | `panics` | — |
| `src/admission.rs` | 197 | 16 (6) | `unsafe` | Shared limits for admitted batch work, including lanes queued inside Rayon. |
| `src/batch/placement/tests.rs` | 150 | 8 (0) | `panics` | — |
| `src/batch/placement.rs` | 124 | 6 (2) | `unsafe` | Worker-local scheduling for a pool that has not yet accepted work. |
| `src/batch.rs` | 180 | 10 (8) | — | Maximum number of independent environments in one pool. |
| `src/budget.rs` | 73 | 6 (5) | `locks` | Host-owned spending shared by all attached worlds and their descendants. |
| `src/deadline.rs` | 170 | 9 (4) | `locks` | One sleeping timer per timed executor. Never transfer the Store to a peer. |
| `src/lib.rs` | 617 | 30 (24) | — | Native Wasmer environments with isolated branches and transactional calls. |
| `src/parity.rs` | 124 | 3 (2) | — | Maximum size of a single recorded episode, including its line ending. |
| `src/persistence.rs` | 144 | 5 (3) | — | Save a compressed WCHK archive to a trusted local directory. |
| `src/reactor.rs` | 370 | 10 (3) | `locks` | An isolated request/response guest with one warm executor and lazy saves. |
| `src/receipt.rs` | 183 | 7 (5) | — | Record a rollout as it runs, and check a receipt by running it again. |
