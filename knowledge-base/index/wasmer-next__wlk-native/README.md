# Crate Index: `wlk-native` (`vendor/wasmer-next/wlk/crates/native`)

- **Source tree:** `wasmer-next` · **Files:** `30` · **Lines:** `13634` · **Functions:** `509` (`173` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/clock.rs` | 618 | 36 (6) | `unsafe`, `locks`, `panics` | The WLK host for native guests, whose monotonic clock is the host's `CLOCK_MONOTONIC`, and |
| `src/cputime.rs` | 127 | 13 (7) | `unsafe`, `panics` | CPU time of native tasks, from the host's `/proc`. |
| `src/device.rs` | 824 | 29 (12) | `unsafe`, `mmap-cow`, `locks` | Host devices: GPU render nodes and other allowlisted character devices, with the dma-bufs |
| `src/elf.rs` | 254 | 12 (4) | — | Bounded validation and interpreter discovery for Linux x86_64 ELF executables. |
| `src/exec.rs` | 745 | 34 (10) | `unsafe`, `mmap-cow`, `locks` | Native image validation and handoff for the WLK process supervisor. |
| `src/fs.rs` | 815 | 22 (6) | `unsafe` | Linux x86_64 filesystem syscall translation for the native tracee. |
| `src/hostfd.rs` | 488 | 24 (16) | `unsafe`, `mmap-cow`, `locks`, `panics` | Host objects behind WLK descriptors (design D1 of the native GUI plan). |
| `src/hostfs.rs` | 321 | 36 (3) | `unsafe`, `locks` | The hostfs driver: one WLK file per registered host object ([`crate::hostfd`]). |
| `src/hostops.rs` | 321 | 10 (4) | `unsafe`, `mmap-cow`, `locks` | Calls the adapter serves on host objects ([`crate::hostfd`]) rather than in WLK. |
| `src/hostsock.rs` | 1546 | 50 (10) | `unsafe`, `panics` | Guest AF_UNIX sockets connected to host services (a Wayland compositor, D-Bus, X11). |
| `src/injection.rs` | 359 | 19 (6) | `unsafe`, `mmap-cow` | A signal-delivery stop that ended an injection: the task is back at its own syscall, to be |
| `src/ioctl.rs` | 73 | 1 (1) | — | Bounded native ioctl argument translation for the syscall bridge. |
| `src/main.rs` | 1693 | 47 (19) | `unsafe`, `mmap-cow`, `locks` | — |
| `src/mapping.rs` | 467 | 15 (1) | `mmap-cow`, `locks` | — |
| `src/memory.rs` | 75 | 6 (6) | — | Stable 32-bit aliases for native addresses. WLK pointers are wasm32, so native pointers |
| `src/msg.rs` | 435 | 17 (2) | `panics` | Native `sendmsg`/`recvmsg` and their `mmsg` forms for WLK sockets. |
| `src/net.rs` | 203 | 6 (2) | — | Native Linux socket syscall translation into WLK's virtual network stack. |
| `src/newfd.rs` | 119 | 3 (1) | — | — |
| `src/notify.rs` | 328 | 8 (5) | `unsafe` | Copies of supervisor descriptors in a tracee's native descriptor table, through the seccomp |
| `src/platform.rs` | 912 | 32 (13) | `unsafe`, `mmap-cow`, `panics` | Synchronous Linux x86_64 seccomp and ptrace events. All ptrace calls stay on the |
| `src/poll.rs` | 342 | 11 (1) | — | Native Linux readiness syscalls (`poll`, `select`, epoll) and the eventfd and timerfd |
| `src/procfs.rs` | 231 | 7 (1) | `unsafe`, `locks` | Native views of the caller's own memory in `/proc`. |
| `src/runtime.rs` | 606 | 5 (1) | `unsafe`, `locks` | Async WLK dispatch loop for the synchronously ptraced native tasks. |
| `src/scheduler.rs` | 166 | 11 (11) | — | Native TID to WLK task bookkeeping for ptrace births and exits. |
| `src/signal.rs` | 616 | 26 (16) | `unsafe`, `locks`, `panics` | Signals: WLK decides, Linux delivers. |
| `src/sync.rs` | 112 | 3 (1) | — | Native clear-TID and futex syscall translation into WLK. |
| `src/sys.rs` | 306 | 9 (2) | `unsafe`, `panics` | Native Linux system-information and process-attribute syscalls translated to WLK. |
| `src/twin.rs` | 256 | 5 (3) | `unsafe`, `panics` | Host twins of WLK files on the root or a volume. |
| `src/volumes.rs` | 88 | 3 (2) | — | Host directory mounts exposed inside a native WLK process. |
| `src/wait.rs` | 188 | 9 (1) | `unsafe`, `panics` | Native Linux `wait4` translation through WLK's virtual child table. |
