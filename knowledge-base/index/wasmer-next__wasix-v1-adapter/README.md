# Crate Index: `wasix-v1-adapter` (`vendor/wasmer-next/lib/wasix/v1-adapter`)

- **Source tree:** `wasmer-next` · **Files:** `41` · **Lines:** `17332` · **Functions:** `749` (`324` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/abi/errno.rs` | 144 | 4 (1) | — | v1 error numbers: WASI's `errno` (a `u16`, alphabetical) plus the WASIX additions after |
| `src/abi/fs.rs` | 329 | 7 (3) | — | Files, directories and descriptors. |
| `src/abi/mod.rs` | 140 | 7 (3) | — | The WASIX v1 guest ABI for wasm32: errno values, flag bits, enumerations and struct layouts, |
| `src/abi/poll.rs` | 120 | 4 (4) | `panics` | `poll_oneoff` subscriptions and events. |
| `src/abi/proc.rs` | 183 | 2 (2) | — | Processes, threads, signals and terminals. |
| `src/abi/sock.rs` | 394 | 9 (6) | `panics` | Sockets, epoll and events (WASIX). |
| `src/calls/clock.rs` | 157 | 11 (5) | `locks`, `panics` | V1 clock reads and per-process clock_time_set offsets over Linux clocks. |
| `src/calls/dir.rs` | 253 | 11 (1) | `panics` | `fd_readdir`: v1 directory cookies over Linux directory offsets. |
| `src/calls/dynamic.rs` | 460 | 29 (3) | `dlopen`, `panics` | The unchanged v1 libc loader imports and their historical conventions. |
| `src/calls/epoll.rs` | 485 | 23 (3) | `locks`, `panics` | `epoll_create`, `epoll_ctl`, `epoll_wait` over Linux's epoll. |
| `src/calls/event.rs` | 79 | 3 (1) | — | `fd_event`: an eventfd. |
| `src/calls/exit.rs` | 69 | 5 (5) | — | Exits and identity: `proc_exit`, `proc_exit2`, `thread_exit`, `proc_id`, `thread_id`, |
| `src/calls/fs.rs` | 1151 | 54 (37) | `panics` | Descriptor calls (`fd_*` apart from reading, writing, closing and directories), and what the |
| `src/calls/function.rs` | 224 | 9 (8) | `panics` | V1 function imports select their existing buffer conventions before layered dispatch. |
| `src/calls/futex.rs` | 131 | 5 (3) | — | Futexes: `futex_wait`, `futex_wake`, `futex_wake_all` as Linux's private futexes, which the |
| `src/calls/http.rs` | 494 | 27 (3) | `panics` | Canonical bindings for the historical v1 HTTP extension. Layout authority: Wasmer |
| `src/calls/io.rs` | 65 | 3 (3) | — | `fd_read`, `fd_write`, `fd_close`. v1's `iovec` is Linux's wasm32 `struct iovec`, so the |
| `src/calls/mod.rs` | 27 | 0 (0) | — | The v1 import shims, one module per syscall family. |
| `src/calls/path.rs` | 660 | 25 (15) | `panics` | Path calls (`path_*`), `getcwd` and `chdir`. |
| `src/calls/poll.rs` | 617 | 22 (5) | `panics` | `poll_oneoff` over `ppoll_time64`. |
| `src/calls/port.rs` | 929 | 47 (13) | `panics` | WASIX v1 network queries and configuration through `NETLINK_ROUTE`. |
| `src/calls/proc.rs` | 1745 | 56 (13) | `asyncify`, `panics` | Processes: fork, vfork, exec, spawn, join and the parent pid. |
| `src/calls/random.rs` | 29 | 1 (1) | — | `random_get`: `getrandom` straight into the guest buffer. |
| `src/calls/resolve.rs` | 638 | 17 (3) | `panics` | `resolve`: v1's name lookup syscall, which v2 dropped. The compat layer answers it as a |
| `src/calls/signal.rs` | 522 | 26 (9) | `locks`, `panics` | Signals. |
| `src/calls/sock.rs` | 1008 | 41 (23) | `panics` | Sockets: `sock_*` over Linux's socket calls. |
| `src/calls/sockopt.rs` | 718 | 39 (20) | `locks`, `panics` | Socket options: `sock_set_opt_*`/`sock_get_opt_*` and the multicast calls. |
| `src/calls/stack.rs` | 101 | 5 (2) | `asyncify` | `stack_checkpoint`, `stack_restore`: `setjmp` and `longjmp` of wasix-libc's asyncify builds, |
| `src/calls/startup.rs` | 570 | 21 (10) | `panics` | What a v1 process reads at startup: arguments, environment and preopened directories. |
| `src/calls/thread.rs` | 178 | 6 (5) | `panics` | Threads: `thread_spawn_v2` (and its older name `thread_spawn`), wasi-threads' |
| `src/calls/tty.rs` | 303 | 15 (3) | `locks`, `panics` | `tty_get`, `tty_set`: v1's one terminal state for the process, which wasix-libc reads for |
| `src/errno.rs` | 93 | 7 (2) | — | How a v1 shim fails: with what a v2 syscall said, or with a v1 errno of its own. |
| `src/http/browser.rs` | 271 | 11 (2) | `locks`, `panics` | Fetch capability backed by B8's independent I/O worker. No JS object crosses a worker. |
| `src/http.rs` | 110 | 7 (5) | `locks`, `panics` | The historical WAI HTTP extension. Layout authority: Wasmer 6ff2f3c194d^, |
| `src/imports.rs` | 840 | 18 (7) | `asyncify`, `panics` | Every import of the v1 modules, with its wasm signature and how it is served: a shim in |
| `src/instance.rs` | 825 | 44 (22) | `asyncify`, `locks`, `panics` | The per-instance half of the v1 ABI: entry points, signal delivery and vfork resumption as |
| `src/lib.rs` | 339 | 22 (10) | `locks`, `panics` | The WASIX v1 guest ABI (`wasi_snapshot_preview1`, `wasi_unstable`, `wasix_32v1` and `wasi`) |
| `src/memory.rs` | 348 | 33 (11) | `panics` | The address space a v1 shim hands the kernel: the guest's linear memory, plus a scratch |
| `src/process.rs` | 1060 | 43 (23) | `locks`, `panics` | Per-process compat state: what v1 keeps about a process that Linux does not, keyed by pid. |
| `src/rights.rs` | 211 | 9 (9) | — | WASI masks live on descriptor slots, while the kernel carries only opaque attachments. |
| `src/shim.rs` | 312 | 21 (20) | `asyncify`, `panics` | The frame every v1 import runs in, and the one pattern every shim follows: |
