# Crate Index: `wlk-wait` (`vendor/wasmer-next/wlk/crates/wait`)

- **Source tree:** `wasmer-next` · **Files:** `7` · **Lines:** `1979` · **Functions:** `127` (`33` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/lib.rs` | 29 | 0 (0) | — | Readiness for the WASIX kernel: poll masks, wait queues, poll tables and blocking waits. |
| `src/mask.rs` | 173 | 16 (5) | — | A readiness mask: what `Pollable::poll` reports and what `WaitQueue::wake` carries. |
| `src/poll.rs` | 47 | 5 (4) | — | Linux's `poll_table`: what `Pollable::poll` registers its wait queues with. |
| `src/queue.rs` | 414 | 27 (6) | `locks`, `panics` | Something to run when a `WaitQueue` is woken: a sleeping task, a poll or epoll registration. |
| `src/status.rs` | 235 | 10 (2) | `unsafe`, `locks` | Task states for blocking waits (`set_current_state`, `schedule`, `try_to_wake_up`). |
| `src/tests.rs` | 671 | 38 (0) | `locks`, `panics` | A counter of available "items", like bytes in a pipe, with a queue woken when one arrives. |
| `src/wait.rs` | 410 | 31 (16) | `locks`, `panics` | How the kernel tells a waiting task that a signal arrived: Linux's `signal_pending` plus the |
