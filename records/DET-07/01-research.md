# DET-07 · A network shared by 1,024 sandboxes

The baseline is Unified main at 81d8d915. In vendor/wasmer-next/wlk/crates,
vnet-switch/src/lib.rs already assigns exclusive addresses in Switch::backend
(lines 121–146), builds a guest network in Switch::network (148–178) and
discovers listeners in Switch::listeners. Its tests/backend.rs lines 33–96
exercise pairs of sockets. They do not put a thousand independent kernels
and their descriptor tables on one switch. kernel/src/tests/net.rs uses a
FakeNet, so running those tests repeatedly would miss a routing regression.

Use the kernel test fixture in kernel/src/tests/cred.rs::machine_with (19–47)
with Kernel::with_network (kernel/src/lib.rs lines 617–632) before spawn.
This follows the driver boundary in docs/architecture/kernel.md and the
socket-level switch in docs/architecture/networking.md. Each process gets a
fresh kernel, MemFs, 64 KiB of guest memory and network. They share one switch
and reuse a service port on distinct IPs. Route a ring through the actual
socket, bind, listen, connect, accept4, sendto and receive syscalls. Check the
source, bytes, half-close, duplicate binding, teardown and address reuse.
Use the existing nonblocking socket tests and fail promptly on missing traffic.

Compare two peers with 1,024 peers in separate processes. Keep the operation
count and payload sequence fixed. Check received content against expected
bytes and compare SHA-256 across runs. Report setup separately, then per-hop
latencies, throughput and live physical footprint plus RSS. This measures
resident WLK processes with synthetic guest memory and sequential transfers.
It does not measure Wasm execution, host network traffic or concurrent CPU
scheduling. A host TCP benchmark would measure a different network entirely.

Only test code and development dependencies should change. Watch for leaked
listeners, accidental loopback, stale queues and cross-delivery. Keep Darwin
memory accounting out of portable tests and all concrete drivers out of the
kernel's production dependency graph.
