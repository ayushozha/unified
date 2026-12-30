# Crate Index: `wasmer-world` (`vendor/wasmer-next/lib/sdk/world`)

- **Source tree:** `wasmer-next` · **Files:** `40` · **Lines:** `5607` · **Functions:** `246` (`102` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/admission/priority/tests/measure.rs` | 97 | 1 (0) | `panics` | — |
| `src/admission/priority/tests.rs` | 154 | 8 (0) | `panics` | — |
| `src/admission/priority.rs` | 149 | 9 (5) | `locks` | Caller-side wait queues. The lock covers selection, permit changes and wakeups. |
| `src/admission/tests.rs` | 126 | 6 (0) | `panics` | — |
| `src/admission.rs` | 197 | 16 (7) | `unsafe` | Shared limits for admitted batch work, including lanes queued inside Rayon. |
| `src/batch/placement/tests.rs` | 150 | 8 (0) | `panics` | — |
| `src/batch/placement.rs` | 124 | 6 (2) | `unsafe` | Worker-local scheduling for a pool that has not yet accepted work. |
| `src/batch.rs` | 185 | 11 (9) | — | Maximum number of independent environments in one pool. |
| `src/budget.rs` | 73 | 6 (5) | `locks` | Host-owned spending shared by all attached worlds and their descendants. |
| `src/deadline.rs` | 170 | 9 (4) | `locks` | One sleeping timer per timed executor. Never transfer the Store to a peer. |
| `src/events/tests/measure.rs` | 160 | 4 (0) | `locks`, `panics` | — |
| `src/events/tests.rs` | 125 | 4 (0) | `panics` | — |
| `src/events/timing/tests/measure.rs` | 67 | 1 (0) | `panics` | — |
| `src/events/timing/tests.rs` | 97 | 4 (0) | `panics` | — |
| `src/events/timing.rs` | 98 | 10 (8) | — | Retain this value across failed pushes so queue pressure counts toward latency. |
| `src/events.rs` | 84 | 7 (6) | — | Bounded host-side input for an episode. Queue ownership stays outside snapshots. |
| `src/lib.rs` | 624 | 30 (24) | — | Native Wasmer environments with isolated branches and transactional calls. |
| `src/parity/frames/tests/measure.rs` | 82 | 1 (0) | `panics` | — |
| `src/parity/frames/tests.rs` | 115 | 5 (0) | `panics` | — |
| `src/parity/frames.rs` | 75 | 4 (1) | — | WPR1 uses packed little-endian scalars. Input need not be aligned. |
| `src/parity.rs` | 144 | 5 (2) | — | Maximum size of a single recorded episode, including its line ending. |
| `src/persistence/periodic/measure.rs` | 61 | 1 (0) | — | — |
| `src/persistence/periodic/tests.rs` | 129 | 5 (0) | `panics` | — |
| `src/persistence/periodic.rs` | 68 | 3 (3) | — | Checkpoint an exclusive episode runner at committed step boundaries. |
| `src/persistence/recovery/measure.rs` | 65 | 1 (0) | `panics` | — |
| `src/persistence/recovery/tests.rs` | 269 | 11 (2) | `unsafe`, `panics` | — |
| `src/persistence/recovery.rs` | 119 | 3 (1) | — | Keep a single trusted worker on the last complete, on-disk episode. |
| `src/persistence/suspend/measure.rs` | 92 | 1 (0) | — | — |
| `src/persistence/suspend/tests.rs` | 112 | 5 (0) | `panics` | — |
| `src/persistence/suspend.rs` | 72 | 3 (2) | — | A single owner moves between an active world and a temporary checkpoint. |
| `src/persistence.rs` | 162 | 7 (3) | — | Save a compressed WCHK archive to a trusted local directory. |
| `src/reactor/compiler.rs` | 23 | 1 (1) | — | Compilation settings shared by the native package build and the runtime. |
| `src/reactor.rs` | 408 | 12 (4) | `unsafe`, `locks`, `panics` | An isolated request/response guest with one warm executor and lazy saves. |
| `src/receipt.rs` | 183 | 7 (5) | — | Record a rollout as it runs, and check a receipt by running it again. |
| `src/ring/tests/measure.rs` | 103 | 2 (0) | — | — |
| `src/ring/tests.rs` | 148 | 5 (0) | `panics` | — |
| `src/ring.rs` | 126 | 7 (6) | — | A fixed, shared WebAssembly queue. Store-local functions are the only |
| `src/stream/tests/measure.rs` | 50 | 1 (0) | — | — |
| `src/stream/tests.rs` | 172 | 8 (0) | — | — |
| `src/stream.rs` | 149 | 8 (2) | — | A nonblocking host stream and the two functions its guest can use. |
