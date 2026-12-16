# Crate Index: `wasmer-sdk-js` (`vendor/wasmer-next/lib/sdk/js/bindings`)

- **Source tree:** `wasmer-next` · **Files:** `24` · **Lines:** `8582` · **Functions:** `484` (`183` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/gui.rs` | 96 | 2 (2) | — | The GUI grant of a sandbox: windows that are canvases of the page. |
| `src/host_globals.rs` | 103 | 15 (7) | — | The JavaScript host's own globals, as they are when the SDK loads. |
| `src/http_client.rs` | 230 | 10 (0) | `unsafe` | Registry queries and package downloads through the host's `fetch`. |
| `src/lib.rs` | 1617 | 109 (87) | `locks`, `panics` | The Web Worker runtime for `wasmer-sdk`, and its JavaScript API. |
| `src/module_cache.rs` | 66 | 5 (0) | `panics` | The SDK transfers shared module handles with every worker task, so compiled |
| `src/network_functions.rs` | 559 | 24 (7) | — | The JavaScript functions of a sandbox's network: a policy's `resolve` and `connect`, |
| `src/node_network.rs` | 1343 | 86 (9) | `locks`, `panics` | The host network of a sandbox in Node.js: a kernel backend whose connections are |
| `src/package_cache.rs` | 448 | 35 (2) | `unsafe`, `panics` | — |
| `src/package_progress.rs` | 195 | 7 (3) | — | Raw module bytes as a package source, with their SHA-256 from the host's |
| `src/runtime.rs` | 145 | 18 (2) | `panics` | The [`wasmer_sdk::Runtime`] for browsers and Node.js: Web Workers from the |
| `src/task_manager.rs` | 23 | 1 (0) | `unsafe` | JavaScript futures are bound to one worker. WASIX's platform-neutral task |
| `src/tasks/interop.rs` | 215 | 13 (10) | `unsafe`, `panics` | # Safety |
| `src/tasks/mod.rs` | 59 | 0 (0) | — | A thread pool implementation backed by web workers. |
| `src/tasks/post_message_payload.rs` | 175 | 6 (3) | `unsafe`, `panics` | A message that will be sent from the scheduler to a worker using |
| `src/tasks/scheduler.rs` | 854 | 28 (6) | `unsafe`, `locks`, `panics` | How long pool shutdown waits for workers to exit from their own message |
| `src/tasks/scheduler_message.rs` | 195 | 2 (2) | `unsafe` | Messages sent from the [`crate::tasks::ThreadPool`] handle to the |
| `src/tasks/thread_pool.rs` | 193 | 12 (5) | `panics` | The default per-worker budget of dead guest memory (wasmer-sdk#547). |
| `src/tasks/thread_pool_worker.rs` | 145 | 9 (5) | `unsafe`, `panics` | The Rust state for a worker in the threadpool. |
| `src/tasks/timer.rs` | 147 | 7 (2) | `unsafe`, `panics` | — |
| `src/tasks/worker_gate.rs` | 252 | 16 (6) | `unsafe` | Allocator-safe forced termination of pool workers. |
| `src/tasks/worker_handle.rs` | 641 | 25 (11) | `unsafe`, `panics` | How long [`WorkerHandle::terminate_gated`] waits for a doomed worker to |
| `src/tasks/worker_message.rs` | 131 | 6 (3) | `unsafe`, `panics` | A message the worker sends back to the scheduler. |
| `src/wisp.rs` | 516 | 33 (2) | `panics` | WISP carries TCP and name lookups. The page owns the JS bridge. A pool |
| `src/worker_utils.rs` | 234 | 15 (9) | `panics` | Try to extract the most appropriate error message from a [`JsValue`], |
