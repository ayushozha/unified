# Crate Index: `wlk-host` (`vendor/wasmer-next/wlk/crates/host`)

- **Source tree:** `wasmer-next` · **Files:** `12` · **Lines:** `7146` · **Functions:** `447` (`99` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/block.rs` | 259 | 14 (4) | `locks`, `panics` | Running a future to completion on the calling thread, as a blocking syscall does. |
| `src/browser/admission.rs` | 180 | 12 (5) | `locks`, `panics` | — |
| `src/browser/bridge.rs` | 162 | 24 (16) | `unsafe` | Worker transport and JSPI entry points for the browser executor. |
| `src/browser/mod.rs` | 225 | 15 (9) | `locks`, `panics` | Dedicated workers over one shared Rust heap. Build with the recipe in |
| `src/browser/scheduler.rs` | 454 | 25 (8) | `locks`, `panics` | A runtime scheduler word, unrelated to guest futex addresses or kernel futex keys. |
| `src/lib.rs` | 597 | 42 (6) | `locks`, `panics` | What the kernel needs from the host: an executor, clocks, timers, entropy and shared memory |
| `src/loader_cleanup.rs` | 2588 | 157 (23) | `locks`, `panics` | Loader jobs only; unrelated detached host work does not delay runner retirement. |
| `src/terminal.rs` | 1140 | 49 (8) | `unsafe`, `locks`, `panics` | Native inherited host terminals and shared raw-mode leases. |
| `src/timer.rs` | 349 | 15 (2) | `unsafe`, `locks`, `panics` | Native host timers. Linux's kernel/time/hrtimer.c orders timers by hard expiry and |
| `src/tokio_host.rs` | 580 | 40 (5) | `unsafe`, `locks`, `panics` | The host on a tokio runtime: system clocks, native deadline timers, the OS entropy |
| `src/web_host.rs` | 251 | 32 (6) | `panics` | — |
| `src/web_timer.rs` | 361 | 22 (7) | `locks`, `panics` | Browser deadline policy, shared by every worker of one runtime heap. JS owns only the |
