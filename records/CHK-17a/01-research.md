# CHK-17a · Rewind in-flight traffic between virtual machines

On main 81d8d915, vendor/wasmer-next/wlk/crates/vnet/src/net.rs::NetState
owns ordered weak socket tables. ports.rs::PortTable::entries (363) enumerates
all bound sockets, including accepted children from tcp.rs::inherit (1332).
The local TCP transport references both sides of stream.rs::Conn. Its private
Inner owns urgent marks, withheld writes and half-close state (28–59).
udp.rs::Inner (147–190) holds datagrams, error quotes, the active cork and
byte charges. The switch added by DET-07 uses this path for guest peers.
Reading a socket to make a checkpoint would consume data or lose boundaries.
Copying a socket wholesale would retain backends, waiters, namespaces and timers.

Use a bounded, process-local image of pending traffic. Walk ordered port tables
without holding the network lock while acquiring socket locks. Keep weak
identities for the exact namespaces, sockets and connections. Copy a shared
TCP connection once, even when both ends occur in the tables. Include held
writes, EOF, both directions of urgent data, UDP errors and datagram metadata.
Reject unaccepted handshakes, stale identities and a changed topology before
writing any queue. Reuse the original wait queues and notify after restoring
the complete set. Repeated restores must be independent. Keep listeners,
binds and options fixed. The embedder must pause all participants and timers.
Direct backend traffic and coordination across machines are separate steps.

Test real switch-routed peers, empty and truncated messages, half closes,
stale sockets, repeated restores, both sides of a TCP link, resource limits
and concurrent ownership boundaries. Compare live transmission with restoring
the same bytes into the same two kernels. No disk image, guest ABI change,
host transport, runtime compiler or extra dependency is needed.
