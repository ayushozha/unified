# Wasmer Lightweight Kernel (WLK)

This sealed workspace in `wasmerio/wasmer` contains the engine-independent WASIX kernel, syscall interfaces, host services, and filesystem/network drivers used by Wasmer. The engine integration (`wasix-runtime`, `wasix-exec`, `wasix-dylink`, `wasix-load`, `wasix-v1-adapter`) and the canonical ABI generator (`wasix-codegen`) live in `lib/wasix/` of the containing repository. See [docs/architecture/kernel.md](../docs/architecture/kernel.md) and [docs/architecture/abi-and-codegen.md](../docs/architecture/abi-and-codegen.md) for the design.

## Workspace

The workspace contains 23 crates under `crates/`:

| Crate | Description |
| --- | --- |
| [wlk-abi](crates/abi) | Guest-visible WASIX constants, errno values, flags, and struct layouts. |
| [wlk-syscalls](crates/syscalls) | Syscall traits, typed calls, layering, and guest-memory interfaces. |
| [wlk-wait](crates/wait) | Poll masks, wait queues, and blocking readiness waits. |
| [wlk-pages](crates/pages) | Shared host-memory objects mapped into multiple processes. |
| [wlk-host](crates/host) | Host traits and native/browser services for execution, clocks, timers, entropy, and shared memory. |
| [wlk-kernel](crates/kernel) | WASIX syscall implementation for processes, memory, files, signals, and sockets. |
| [wlk-vfs](crates/vfs) | VFS path, mount, permission, and file semantics with filesystem driver interfaces. |
| [wlk-vfs-mem](crates/vfs-mem) | Writable in-memory filesystem driver with sparse files and quotas. |
| [wlk-vfs-host](crates/vfs-host) | Host-directory passthrough filesystem driver with mapped-directory containment. |
| [wlk-vfs-overlay](crates/vfs-overlay) | Overlay filesystem driver combining writable and lower filesystem trees. |
| [wlk-vfs-package](crates/vfs-package) | Read-only WebC package filesystem driver. |
| [wlk-vfs-web](crates/vfs-web) | Browser directory providers implementing the VFS driver interfaces. |
| [wlk-vnet](crates/vnet) | Socket-level networking, namespace ports and routes, in-memory sockets, and backend interfaces. |
| [wlk-vnet-host](crates/vnet-host) | Unix host-socket backend for outbound connections and published guest listeners. |
| [wlk-vnet-switch](crates/vnet-switch) | In-runtime socket switch for machine-to-machine traffic and socket publication. |
| [wlk-vnet-web](crates/vnet-web) | Browser socket backend with bounded queues and frame transports. |
| [wlk-stdio-web](crates/stdio-web) | Bounded browser stdin, stdout, and stderr transports with session lifecycle. |
| [wlk-trace](crates/trace) | Syscall tracing layer that emits each call and its result. |
| [wlk-record](crates/record) | Opt-in, bounded binary syscall and application trajectory recording. |
| [wlk-policy](crates/policy) | Empty placeholder (doc comment only) for syscall filtering. |
| [wlk-checkpoint](crates/checkpoint) | Host-side barrier for coordinated snapshots of paused environments and their switch. |
| [wlk-failure-bank](crates/failure-bank) | Bounded, prioritized archive of hard mid-episode snapshots that later episodes can start from. |
| [wlk-native](crates/native) | Linux x86_64 ELF runner with seccomp/ptrace, WLK filesystem, process, volume, and socket bridges. |
| [wlk-world-lifecycle](crates/world-lifecycle) | One lifecycle, state machine and serialisable record for a world. |

The kernel uses engine-free capability traits. Host implementations provide clocks, timers, randomness, standard I/O, task execution, and platform-specific drivers. Engine-specific imports, Store and Instance ownership, guest memory access, and runtime control stay in Wasmer.

The Linux-only `wlk-native` binary runs selected static and dynamically linked x86_64 Linux programs through WLK. It uses unprivileged seccomp and ptrace, creates no namespaces or cgroups, supports repeatable host volume mappings, and resolves dynamic interpreters and libraries through WLK. See [crates/native/README.md](crates/native/README.md) for tested behavior and syscall limits, and [docs/architecture/native-runner.md](../docs/architecture/native-runner.md) for its current limitations.

The host crate's optional `terminal` feature provides owned native-terminal handles and
shared raw-mode leases without an engine or async runtime. The Wasmer facade owns the
process-stdio and Console routing policy. Native terminal support targets Linux and
macOS 13 or later. The inherited-terminal profile uses Linux `TIOCGDEV` to unify direct
and `/dev/tty` descriptors; independently mounted devpts instances that reuse device
numbers are outside its process-wide identity domain. macOS `/dev/tty` handles are
reopened as verified canonical endpoints, with the original access mode, because XNU
resolves that alias against the calling process on each operation. See the source
contracts in [Linux tty_io.c](https://github.com/torvalds/linux/blob/master/drivers/tty/tty_io.c),
[XNU tty_tty.c](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/tty_tty.c),
and [XNU proc_info.c](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/proc_info.c).
CI runs the terminal regressions and strict Clippy with default features disabled on
Linux and macOS, using a macOS deployment target of 13.0. A newer macOS CI runner
does not by itself establish execution coverage on macOS 13.


## Build

Install Rust 1.96 through rustup. Common checks are:

```sh
cargo check --workspace --locked
cargo test -p wlk-native --test smoke --locked
cargo run -p wlk-native -- --help
cargo clippy --workspace --all-targets --locked -- -D clippy::all
cargo nextest run --workspace --locked
cargo check -p wlk-host --features tokio --locked
rustup target add wasm32-unknown-unknown
cargo check -p wlk-host --features browser --target wasm32-unknown-unknown --locked
```

CI (`.github/workflows/wlk.yml`, on a sparse checkout of `wlk/`) runs formatting, native check and lint, Rust and browser protocol tests, the engine-free dependency check (`scripts/check-engine-free.py`), and supported wasm32 checks; `cargo deny` for `wlk/` runs in the cargo-deny job of `.github/workflows/test.yaml` with the root `deny.toml`. The browser worker/TLS integration recipe requires its pinned nightly, Rust source, Node, Chromium, and a matching `wasm-bindgen` CLI; see [the host browser test guide](crates/host/tests/browser/README.md).

Wasmer consumes these local crates by path. This workspace keeps its own toolchain,
Cargo.lock and CI, and may not depend on engine crates. Its crates are
`publish = false`; the containing repository is public.
