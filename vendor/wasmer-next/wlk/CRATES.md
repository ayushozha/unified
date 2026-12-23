# Wasmer Lightweight Kernel (WLK)

WLK is the engine-independent WASIX kernel that [Wasmer](https://wasmer.io/) runs WASIX programs on: the syscall interfaces and their implementation, the host services the kernel needs, and its filesystem and network drivers. It has no WebAssembly engine dependency; Wasmer's `wasix-*` crates connect it to the engine.

The crates are developed together in [wasmerio/wasmer](https://github.com/wasmerio/wasmer/tree/main/wlk) and released together with one version. They are at 0.0.x: their API changes without notice between releases. API documentation is on docs.rs.

| Crate | Description |
| --- | --- |
| [wlk-abi](https://docs.rs/wlk-abi) | Guest-visible WASIX constants, errno values, flags, and struct layouts. |
| [wlk-syscalls](https://docs.rs/wlk-syscalls) | Syscall traits, typed calls, layering, and guest-memory interfaces. |
| [wlk-wait](https://docs.rs/wlk-wait) | Poll masks, wait queues, and blocking readiness waits. |
| [wlk-pages](https://docs.rs/wlk-pages) | Shared host-memory objects mapped into multiple processes. |
| [wlk-host](https://docs.rs/wlk-host) | Host traits and native/browser services for execution, clocks, timers, entropy, and shared memory. |
| [wlk-kernel](https://docs.rs/wlk-kernel) | WASIX syscall implementation for processes, memory, files, signals, and sockets. |
| [wlk-vfs](https://docs.rs/wlk-vfs) | VFS path, mount, permission, and file semantics with filesystem driver interfaces. |
| [wlk-vfs-mem](https://docs.rs/wlk-vfs-mem) | Writable in-memory filesystem driver with sparse files and quotas. |
| [wlk-vfs-host](https://docs.rs/wlk-vfs-host) | Host-directory passthrough filesystem driver with mapped-directory containment. |
| [wlk-vfs-overlay](https://docs.rs/wlk-vfs-overlay) | Overlay filesystem driver combining writable and lower filesystem trees. |
| [wlk-vfs-package](https://docs.rs/wlk-vfs-package) | Read-only WebC package filesystem driver. |
| [wlk-vfs-web](https://docs.rs/wlk-vfs-web) | Browser directory providers implementing the VFS driver interfaces. |
| [wlk-vnet](https://docs.rs/wlk-vnet) | Socket-level networking, namespace ports and routes, in-memory sockets, and backend interfaces. |
| [wlk-vnet-host](https://docs.rs/wlk-vnet-host) | Unix host-socket backend for outbound connections and published guest listeners. |
| [wlk-vnet-switch](https://docs.rs/wlk-vnet-switch) | In-runtime socket switch for machine-to-machine traffic and socket publication. |
| [wlk-vnet-web](https://docs.rs/wlk-vnet-web) | Browser socket backend with bounded queues and frame transports. |
| [wlk-stdio-web](https://docs.rs/wlk-stdio-web) | Bounded browser stdin, stdout, and stderr transports with session lifecycle. |
| [wlk-trace](https://docs.rs/wlk-trace) | Syscall tracing layer that emits each call and its result. |
| [wlk-record](https://docs.rs/wlk-record) | Opt-in, bounded binary syscall and application trajectory recording. |
| [wlk-policy](https://docs.rs/wlk-policy) | Offline package identities, command admission, stdin, private workspace and sandbox loopback permissions. |
| [wlk-rollout-receipt](crates/rollout-receipt) | Signed, byte-stable receipts for deterministic rollouts, with signature and hash chain checks. |
| [wlk-checkpoint](https://docs.rs/wlk-checkpoint) | Host-side barrier for coordinated snapshots of paused environments and their switch. |
| [wlk-world-lifecycle](https://docs.rs/wlk-world-lifecycle) | One lifecycle, state machine and serialisable record for a world. |
| [wlk-state-store](https://docs.rs/wlk-state-store) | Versioned records with compare-and-swap commits and fenced leases in one crash-consistent store. |
| [wlk-failure-bank](https://docs.rs/wlk-failure-bank) | Bounded, prioritized archive of hard mid-episode snapshots that later episodes can start from. |
| [wlk-observation-frames](https://docs.rs/wlk-observation-frames) | Checked image, audio and tensor observation frames in guest memory. |
| [wlk-cpu-governor](https://docs.rs/wlk-cpu-governor) | Keeps CPU worlds off the cores and memory a GPU training job needs, with cgroup v2 (`wasmer-rolloutd`). |

## License

MIT. See [LICENSE](https://github.com/wasmerio/wasmer/blob/main/wlk/LICENSE).
