# DET-08 · Replay a virtual socket conversation

Main 81d8d915 includes a socket-level network. In vendor/wasmer-next/wlk,
crates/vnet/src/lib.rs explicitly excludes a packet stack. Its api.rs::Socket
(lines 701–795) exchanges SendMsg and RecvMsg values (84–122). These retain
addresses, flags, control data and a full datagram length separate from the
bytes copied. kernel/src/socket.rs::recv_stream_to (228–261) can peek before a
guest copy. A logger that only records successful writes would miss truncated
UDP datagrams, failed nonblocking attempts, TCP EOF and repeated peeks.

Reuse the DET-05 compact stream with a new event tag appended after DET-11.
Offer a feature-gated adapter to the actual wlk-vnet::Socket interface. Supply a
stable channel identifier per endpoint, including its protocol. Serialize
operations through mutable access to a recorder. Store the request and the
result of the live send, receive or shutdown without changing its return.
The replay path has no socket reference. Verify order, channel, payload,
destination, flags, control data, timestamp and buffer capacity before moving the
cursor or copying data. Keep branch cursors independent. A full log cannot be
exported.

Follow crates/vnet-switch/tests/backend.rs (33–96) for real paired TCP and UDP
fixtures. Match the kernel's 128 KiB control-data bound in net.rs:66. The
pinned bincode 2.0.1 src/features/impl_std.rs lines 399–411 encode only IP and
port for SocketAddrV6. Preserve flow and scope explicitly. Reject malformed
lengths, truncated records, invalid successes and out-of-order operations.

Benchmark capture against separate-process playback, including digest, cold
setup and resident memory. Exercise live and recorded results through the
public data-plane adapter. Do not claim host packet capture, all syscall replay
or a snapshot of connection setup. No change to ordinary kernel socket paths,
the default runtime, or guest ABI is necessary.
