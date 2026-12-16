# Networking

The WASIX v2 kernel implements networking at the socket layer. There is no
TCP/IP stack and nothing is turned into packets. A guest can only observe sockets
(ports, `bind` conflicts, accept queues, addresses, options, errno), and
in-memory streams plus host sockets reproduce all of that with Linux semantics
and per-namespace port spaces. A packet path would need a full TCP/IP stack and
buy the guest nothing it can see.

| Crate (`wlk/crates/…`) | Package | Role |
| --- | --- | --- |
| `vnet` | `wlk-vnet` | One network namespace (`Net`): port tables, interfaces and routes, in-memory streams and datagram queues, ICMP, raw and SCTP sockets, the DNS server, publishing, and the `Backend` trait |
| `vnet-host` | `wlk-vnet-host` | Backend over host sockets: outbound connections, published ports, host DNS (Unix only) |
| `vnet-switch` | `wlk-vnet-switch` | In-process switch that connects the namespaces of several machines by address ([README](../../wlk/crates/vnet-switch/README.md)) |
| `vnet-web` | `wlk-vnet-web` | Browser backend over a WebSocket relay or WISP provider ([README](../../wlk/crates/vnet-web/README.md)) |
| `kernel` | `wlk-kernel` | The socket layer (`src/socket.rs`, `src/net.rs`), Unix sockets, vsock, packet sockets, netlink |

The kernel never depends on a concrete backend; the embedding facade
(`lib/wasix/runtime`) and the SDK pick one. See [kernel.md](kernel.md) for the rest
of the kernel.

## Where a connection goes

| Destination | How it is carried | Ports |
| --- | --- | --- |
| Same namespace, including loopback | In-memory stream between the two sockets | One guest port space |
| Another namespace across a veth | Handed to the peer namespace's sockets in memory | Each namespace has its own |
| Another machine on a virtual switch | Connection or datagram routed to the machine that owns the address | Each machine has its own address; guest source ports are kept |
| Anything else, through the host backend | The backend opens a host socket on the guest's behalf | The guest port is virtual; the host picks its own |
| No backend | Unreachable | Loopback only |

Host and guest ports meet only through [publishing](#publishing).

## The kernel and vnet contract

The interface is `wlk/crates/vnet/src/api.rs`:

- **The kernel's socket layer** decodes and encodes guest structs and owns
  descriptors, blocking, `SO_RCVTIMEO` and `SO_SNDTIMEO`, signals, Unix sockets,
  and the `SOL_SOCKET` options that only describe the descriptor. Without a
  network, IP `socket` calls fail with `EAFNOSUPPORT`.
- **`Network`** is one namespace: `socket(domain, kind, protocol)` (Linux's
  `inet_create`), its port tables and its interfaces. `Net::view(backend)` gives
  another handle to the same namespace with a backend of its own: sockets made
  through it share the ports, loopback, interfaces and settings, and send what
  leaves the namespace to that backend. An embedder that runs several machines
  on one namespace gives each a view, to tell their outbound work apart.
- **`Socket`** is one IP socket, wrapped by the kernel as an open-file object. Its
  operations (`bind`, `listen`, `accept`, `connect`, `send`/`recv` with control
  messages, options, ...) are synchronous and non-blocking, returning `EAGAIN` or
  `EINPROGRESS`, as Linux's protocol operations with `O_NONBLOCK`. `poll` matches
  `tcp_poll` and `udp_poll`; the kernel blocks by waiting for poll events and
  retrying, as `sk_wait_event` does. Errors are `Errno` values with Linux's
  meaning and precedence.
- **`Backend`** carries traffic leaving the namespace: `connect` returns a
  `BackendStream`, `datagram` a `BackendDatagram`, `publish` and
  `publish_datagram` serve host ports, `lookup` answers the DNS server's
  questions, and optional hooks carry ICMP echo (`ping`), link-layer frames
  (`frames`), vsock (`vsock_cid`, `vsock_connect`, `vsock_listen`), in-runtime
  peers (`peer_network`), endpoints shared between sandboxes
  (`endpoint_namespace`) and the embedder's network provider controls
  (`provider`; see [SDK and CLI](sdk-and-cli.md)).
- **vnet's `NetworkPolicy` trait** is an optional embedder admission policy
  (`NetConfig::policy`): it admits TCP/UDP socket addresses per direction and DNS
  names before local routing and the backend. Other IP transports and external
  vsock are refused while one is installed, so they cannot bypass it. `wasmer run
  --net=<RULES>` installs one.

Backends do their I/O off the guest's thread and wake, from there, the wait queue
of the guest socket an object serves. That queue is handed to the backend when
the object is made, and a socket has one wait queue for its whole life, so
waiters registered before the backend object existed are not lost. A published
datagram endpoint exists before any socket, so attaching it switches the
endpoint's queue, never the socket's.

## Namespaces, interfaces and routes

Port spaces belong to network namespaces. `unshare(CLONE_NEWNET)` gives a fresh
port space with only loopback (down, as on Linux); the machine's first namespace
starts with loopback up and, behind a backend, the uplink.

Interfaces and routes (`wlk/crates/vnet/src/iface.rs`) are kernel tables served
over netlink (`wlk/crates/kernel/src/netlink/rtnl.rs`) and `SIOC*` ioctls, so
`ip addr`, `getifaddrs` and routing lookups work. No frames sit behind them.

- They change as Linux's do (`net/ipv4/devinet.c`, `fib_*.c`,
  `net/ipv6/addrconf.c`, `route.c`): an address brings its prefix route, a gateway
  must be reachable through a connected route, `down` drops an interface's IPv4
  routes and IPv6 addresses, `up` gives it its link-local address. Duplicate
  address detection succeeds at once and there is no neighbour discovery.
- The routing table decides what is local, the source address of an unbound
  socket, and where traffic leaves: through the uplink to the backend, across a
  veth, or nowhere. A lookup without a route is `ENETUNREACH`; unreachable,
  blackhole and prohibit routes fail as Linux's do.
- Changes take one lock for every namespace (`rtnl_lock`), so moving an interface
  between namespaces is one change.
- **The uplink** (by default `eth0`, 10.0.2.15/24 via gateway 10.0.2.2, slirp's
  layout) and **loopback** cannot be deleted (`EOPNOTSUPP`) or moved (`EINVAL`).
  The uplink's addresses, routes, name and MTU can change, but only in what the
  guest sees: traffic still leaves through the backend.
- **Guest-made interfaces**: `dummy` interfaces and `veth` pairs (`ip link add`),
  which can move to another namespace. A veth joins namespaces at the socket
  level: a `connect` or datagram routed out one end reaches the namespace at the
  other end if that namespace holds the destination address. There is no
  forwarding. A destination the peer does not hold is unreachable: a stream
  `connect` fails with `EHOSTUNREACH` at once (where Linux fails after neighbour
  resolution gives up), and a datagram gets the host-unreachable error Linux sends
  when resolution fails. Deleting one end deletes the other. This exists because
  LTP's network tests and `ip netns` setups need traffic between namespaces, and
  the socket layer already pairs sockets in memory.
- **Sysctls.** `/proc/sys/net` (`wlk/crates/kernel/src/procfs/sysnet.rs`) shows
  the opener's namespace. Values are per namespace and interface, writable by root
  and by holders of `CAP_NET_ADMIN` over the namespace's owner. IPv4 `conf` values
  follow `devinet_sysctl` (`wlk/crates/kernel/src/devinet.rs`). `disable_ipv6`
  and the ICMP settings (`ping_group_range`, `icmp_echo_ignore_*`, the ICMP rate
  limits) act; most others describe packet handling and have no effect. The port
  range, `ip_unprivileged_port_start` and `somaxconn` are read-only. Nodes are
  the same for every namespace and resolved at open: an interface name the
  opener's namespace lacks is found by lookup but fails to open with `ENOENT`,
  where Linux fails the lookup.

## Port tables

`Net` keeps one port table per protocol (`wlk/crates/vnet/src/ports.rs`), shared
by IPv4 and IPv6 as Linux's bind hash is, so a dual-stack `[::]` socket collides
with IPv4 sockets on its port unless it is `IPV6_V6ONLY`. IPv4-mapped addresses
are stored as IPv4. The port tables never consult the host; a port bound on the
host affects the guest only through strict auto-publishing (see
[Publishing](#publishing)).

- **Conflicts** follow `inet_bind_conflict`: two sockets conflict when their
  addresses overlap, unless both set `SO_REUSEADDR` and the existing one is not
  listening, or both set `SO_REUSEPORT` with the same owner (the creator's
  filesystem uid). `listen` re-checks. UDP shares with `SO_REUSEADDR` on both,
  whatever the state.
- **Errors, in Linux's order:** `EADDRNOTAVAIL` for an address on no up interface
  (unless `IP_FREEBIND`), `EACCES` below `ip_unprivileged_port_start` (1024)
  without the capability, `EINVAL` when already bound, `EADDRINUSE` on a conflict.
- **Ephemeral ports** come from `ip_local_port_range` (32768-60999) from a seeded
  random offset. `bind` to port 0 tries odd ports first; `connect` tries even
  ports first and may share a port with other connected sockets that have a
  different peer. `SO_REUSEADDR` sockets scan the lower half of the range first.
  Running out fails `bind` with `EADDRINUSE` and `connect` with
  `EADDRNOTAVAIL`.
- Accepted sockets share the listener's port. Closing a socket frees its port at
  once: there is no `TIME_WAIT`.

## Streams and datagrams

- **TCP inside a namespace** (`wlk/crates/vnet/src/tcp.rs`). `connect` to a local
  listener creates the accepted socket at once and pairs the two with an
  in-memory connection. When the accept queue holds more than `backlog`, the
  client waits in `SYN_SENT` (`EINPROGRESS`) until `accept` makes room. Closing
  the listener resets queued connections. A port nobody listens on is
  `ECONNREFUSED` at once.
- **Buffering.** Each direction queues up to the receiver's `SO_RCVBUF` plus the
  sender's `SO_SNDBUF`, in payload bytes; both are doubled and clamped as Linux
  does. Writes are partial when the queue fills, then `EAGAIN`.
- **Close and shutdown** follow `tcp_close` and `tcp_reset`: closing with unread
  data or `SO_LINGER` zero resets the peer (`ECONNRESET`, or `EPIPE` once it saw
  the FIN). A write to a peer that closed normally succeeds once, then `EPIPE`.
- **Readiness** is `tcp_poll`'s: a fresh socket is `OUT|WRNORM|HUP`, `RDHUP`
  follows the peer's FIN, `HUP` needs both directions shut, and `ERR` shows while
  `SO_ERROR` is set.
- **Urgent data** is BSD's, as Linux's with `tcp_stdurg` off. `vnet::RecvQueue`
  keeps the receive queue as `tcp_sock` does (`urg_data`, `urg_seq`): reads stop
  in front of the mark, `recv(MSG_OOB)` reads the byte once, and `SIOCATMARK`,
  `SIOCINQ` and `POLLPRI` follow `tcp_ioctl` and `tcp_poll`. A wakeup with `PRI`
  makes the kernel send `SIGURG` to the socket's owner.
- **UDP** (`wlk/crates/vnet/src/udp.rs`). Datagrams are copied between receive
  queues. A queue drops new datagrams once it holds more than `SO_RCVBUF`,
  charging each payload plus a fixed 768-byte overhead. Connected sockets receive
  only from their peer and learn `ECONNREFUSED` when nobody is bound to the peer's
  port. `MSG_PEEK` and `MSG_TRUNC` work. Sends fail in `udp_sendmsg`'s order and
  control messages are checked as Linux checks them; `IP_PKTINFO`/`IPV6_PKTINFO`
  choose the source and `UDP_SEGMENT` splits a send.
- **Multicast** (`wlk/crates/vnet/src/mcast.rs`). Sockets join groups on an
  interface, with per-membership source filters (`IP_ADD_SOURCE_MEMBERSHIP`,
  `MCAST_MSFILTER` and the rest). A group datagram leaves by the multicast
  interface, loops back with `IP_MULTICAST_LOOP`, crosses a veth whose peer end is
  in the group, and is copied to every socket on the port that the group and its
  filter allow. `/proc/net/igmp` and `igmp6` list memberships. There are no IGMP or
  MLD messages and no multicast to the host.

## Other socket types

- **ICMP** (`wlk/crates/vnet/src/icmp.rs`) moves as messages: what an IP packet
  would carry (addresses, hop limit, ICMP bytes) goes to the namespace that holds
  the destination. Ping sockets (`SOCK_DGRAM` with `IPPROTO_ICMP`/`ICMPV6`) are
  allowed for the groups in `net.ipv4.ping_group_range` (nobody by default); raw
  ICMP sockets need `CAP_NET_RAW`. Each namespace answers echo requests, routes
  echo replies to the ping socket of their identifier, and hands errors to the
  socket of the datagram they quote; a UDP datagram nobody takes gets a port
  unreachable. Outgoing ICMP follows Linux's rate limits
  (`wlk/crates/vnet/src/ratelimit.rs`). Echo requests to the uplink leave through
  a host ICMP datagram socket (`Backend::ping`); where the host refuses, the send
  fails with `EPERM`. Only echo requests go to the host.
- **Raw sockets** of other protocols (`wlk/crates/vnet/src/raw.rs`, with
  `CAP_NET_RAW`) get a copy of every packet of their family and protocol arriving
  in the namespace, with headers made up from the message, and their sends are
  delivered as `ip_local_deliver_finish` would. TCP makes no segments, so raw TCP
  sockets hear only raw sends, and nothing raw leaves for the host.
- **Socket filters** (`wlk/crates/vnet/src/bpf.rs`): classic BPF
  (`SO_ATTACH_FILTER`, checked as `bpf_check_classic`) runs over what UDP, ping,
  raw ICMP, packet, netlink and Unix datagram sockets receive, against a made-up `sk_buff`
  view. There is no eBPF.
- **Packet sockets** (`AF_PACKET`, `wlk/crates/kernel/src/net/packet.rs`, with
  `CAP_NET_RAW`) get Ethernet frames on the uplink from backends that implement
  `Backend::frames`, with raw and cooked delivery, protocol filtering and BPF.
  Without frame support, sends fail with `EOPNOTSUPP` and nothing is received.
- **SCTP** (`wlk/crates/vnet/src/sctp.rs`, `wlk/crates/kernel/src/net/sctp.rs`):
  one-to-one and one-to-many sockets as `net/sctp/socket.c` has them, with
  associations only inside the machine (one namespace or across a veth). An
  association is a pair of in-memory ends, so handshake and shutdown complete at
  once. Messages keep their boundaries, stream and PPID; subscribed notifications,
  the packed-address options, peel-off and `/proc/net/sctp/*` work. Nothing SCTP
  leaves the machine.
- **Unix sockets** (`wlk/crates/kernel/src/unix.rs`) are a separate kernel
  facility. Their abstract namespace is per network namespace. Streams carry an
  out-of-band byte (as `CONFIG_AF_UNIX_OOB`), which sends `SIGURG` to the
  socket's owner even without `O_ASYNC` and, with an `F_SETSIG` signal, `POLL_PRI`
  before the data's `POLL_IN` (`queue_oob`). `SCM_RIGHTS`
  counts in-flight files against the sender's `RLIMIT_NOFILE`, and sockets kept
  alive only by messages in flight are collected as Linux's `unix_gc` does.
- **vsock** (`wlk/crates/kernel/src/net/vsock.rs`): `AF_VSOCK` stream and
  seqpacket sockets as `af_vsock.c`. Local and own-CID connections loop back in
  the kernel with virtio-vsock's credit, shutdown and reset rules. When the backend
  carries vsock, the machine is a guest with that CID and every other CID is the
  host's: `vnet-host`'s `VsockConfig` routes streams to host Unix sockets by
  firecracker's `<path>_<port>` convention or to the host's own `AF_VSOCK`
  (`MachineBuilder::vsock`). The Unix-socket bridge reports host peers as CID 2
  and `VMADDR_PORT_ANY`, since Unix sockets carry no vsock source address.
  Without a vsock backend, the machine's CID is 1 and host CID 2 is the machine
  itself. All namespaces share one bind table. There is no datagram transport
  (`ENODEV`), and the host bridge carries no seqpacket.
- **Netlink.** Besides routing, `NETLINK_SOCK_DIAG`
  (`wlk/crates/kernel/src/netlink/diag.rs`) answers `inet_diag`, `udp_diag`,
  `raw_diag`, `unix_diag` and SCTP dumps from the port tables, so `ss` (including
  `ss -p`) works; `SOCK_DESTROY` is `EOPNOTSUPP`. `NETLINK_GENERIC`
  (`netlink/generic.rs`) registers only `nlctrl`. `NETLINK_KOBJECT_UEVENT` admits
  binds but generates no events. `NETLINK_USERSOCK` works per namespace.

## Publishing

Publishing maps host ports onto guest sockets. It is the only place host and
guest ports meet.

- **Explicit publishing** (`Net::publish`, `wasmer run --publish
  [HOST_IP:]HOST_PORT:GUEST_PORT`): the backend listens on the host and hands each
  accepted connection to whichever guest listener holds the address at that
  moment. `getpeername` reports the real host peer. The backend accepts on the
  host only while the guest accept queue has room, so a full queue leaves
  connections in the host's backlog, as Linux leaves a SYN to a full queue
  unanswered; a connection with no guest listener at all is reset. The host
  listener's backlog is `somaxconn`'s default (4096). `--publish` binds host
  127.0.0.1 unless the option names a host address.
- **UDP publishing** (`--publish …/udp`): a host UDP socket bound to the published
  port serves the first guest socket bound where the publication reaches, and that
  socket's datagrams to outside addresses leave from the published port, so
  clients see replies from the address they asked. With no socket attached,
  arrivals are dropped.
- **Auto-publishing** (`NetConfig::auto_publish`, off by default in the kernel):
  the namespace watches `listen` and explicit UDP `bind`s and mirrors the port on
  the host, same port. One host address is configured for loopback-bound sockets
  and one for the rest; either may be none. `wasmer run --auto-publish=same` (the
  default) and the SDK's `AutoPublish::SameAddress` publish loopback on host
  loopback and the rest on the host's wildcard address; `--auto-publish=loopback`
  publishes everything on host loopback, and `off` disables it. The host
  listener's backlog is the guest's `listen` backlog. An `SO_REUSEPORT` group
  shares one host listener, a port an explicit publication holds is left to it,
  and a host without IPv6 gets an IPv6 socket's port on IPv4.
- **Strict or logged failure.** In strict mode (what `wasmer run` and the SDK
  use), a host port that is taken or that the host user may not bind fails the
  guest's `listen` or `bind` with the host's errno, but only for a port the
  program chose. Otherwise, and always for explicit publications, failure is only
  logged.
- **Loopback through a wildcard publication.** A connection from the host's
  loopback to a wildcard publication with no guest listener at the routed address
  goes to a guest listener on loopback at that port, as the host's own wildcard
  listener would serve it.

The **gateway alias** (`NetConfig::host_loopback_alias`, by default the gateway
10.0.2.2) maps to the host's loopback in both directions.

## DNS

`resolv.conf` (`NetConfig::nameservers`) names one of three things, chosen with
`wasmer run --dns=builtin|host|none` or `MachineBuilder::dns`:

- **`builtin`** (the default): the namespace's own DNS server
  (`wlk/crates/vnet/src/dns.rs`, `NetConfig::dns_server`), a host on the uplink at
  slirp's 10.0.2.3 (and `<prefix>::3` on an IPv6 uplink). A route to it leads to
  the namespace itself, not the backend. It answers UDP and TCP (RFC 7766) on port
  53 and echo requests, and refuses everything else. It answers A, AAAA, CNAME and
  PTR from the backend's resolver (`Backend::lookup`), `localhost` itself (RFC
  6761), and forwards every other query to the host's name servers unchanged.
  An unknown name is `NXDOMAIN`, a name without an address of the asked family
  `NOERROR` with no answer, a failed lookup `SERVFAIL`, a question the backend
  will not answer `REFUSED`. Answers longer than 512
  bytes (or the query's EDNS size) set TC so the client retries over TCP.
- **`host`**: the host's name servers directly. `vnet-host::host_nameservers`
  derives them from the host's `resolv.conf`, routing loopback resolvers through
  the gateway alias.
- **`none`**: only the guest's `/etc/hosts`.

Why a built-in server: guests could otherwise only reach host name servers that
are not on a loopback address, which left programs without DNS on hosts with a
local stub resolver (systemd-resolved, dnsmasq). The built-in server works
wherever the host resolves.

`vnet-host`'s resolver (`wlk/crates/vnet-host/src/resolver.rs`) runs host lookups
on up to four worker threads of its own: the hosts file, then `getaddrinfo` of
the absolute name (so the host's search list never applies), `getnameinfo` for
addresses, and forwarded queries to the host's name servers (a local stub
included), over UDP and again over TCP when truncated. Answers are cached for 30
seconds and given as the TTL, missing names for 5 seconds, failures not at all;
concurrent lookups of one name share one host call.

There are no `port_*` or `resolve` syscalls: Linux has none. Network
configuration is netlink or the embedder's, and DNS is userspace.

## Host backend

`wlk-vnet-host` (`wlk/crates/vnet-host`) runs one mio reactor thread per
`HostBackend`, never tokio, and is Unix only.

- Guest-side stream and datagram objects are buffers (256 KiB per direction for
  streams, 256 KiB of queued datagrams) that the guest reads and writes without
  blocking. Outgoing datagrams go straight to the host socket: one the host
  cannot take is `EAGAIN`, and the reactor wakes the socket once the host socket
  is writable again.
- The reactor moves bytes between the buffers and the host sockets. Guest activity
  marks a stream dirty and wakes the reactor through a `mio::Waker`; the reactor
  wakes guest wait queues from its own thread.
- **Options** the host socket acts on (`TCP_NODELAY`, keepalive and its timers,
  `SO_LINGER`) follow the guest socket, including options set before `connect` or
  inherited from the listener.
- **Urgent data** crosses the bridge: the host socket keeps urgent bytes inline,
  and the reactor asks `SIOCATMARK` and reads no further than the mark, so the
  guest queue gets the mark at the right byte. A guest `MSG_OOB` byte is sent to
  the host alone with `MSG_OOB`.
- Host errors keep their Linux errno. Dropping the guest's handle flushes and
  closes the host socket, or resets it when unread data or `SO_LINGER` zero call
  for that. An orphan still flushing is reset once its peer has taken nothing for
  60 seconds (standing in for `tcp_fin_timeout`) or its `SO_LINGER` time is up.

## Virtual switch

`wlk-vnet-switch` connects several machines in one process. Each machine gets
its own `Net` from `Switch::network(address, prefix)`, with one unicast address and
a prefix route; machine peers use the `Backend::peer_network` hook and vnet's
cross-namespace socket path, so guest source ports, bind conflicts, accept queues
and UDP semantics stay per machine. No host sockets are involved. `listeners()`
gives a snapshot of reachable TCP listeners for service discovery. Details are in
the [crate README](../../wlk/crates/vnet-switch/README.md).

## Checkpointing a paused switch

Stop the participating machines, socket timers and direct switch clients
together. Call `Switch::checkpoint(limit)` to take a reusable, process-local
image of in-flight traffic. The limit covers pending TCP and UDP payloads,
datagram queue charges and quoted errors. Object and index metadata are
additional. No live wait queues or socket handles are copied into the image.
A checkpoint does not keep a closed port reserved.

Use `Switch::restore(&image)` on the same switch after stopping the group
again. Keep addresses, connections, listeners, attached sockets and options
fixed. Replacing a socket at its former address invalidates the image. Both
sides of local TCP must be present. Finish handshakes and accept all waiting
clients before capture. A failed preflight leaves the current queues intact.
All pending bytes and shutdown states are installed before notifying waiters.

`NamespaceQueues` alone covers only the namespace queues. Prefer the switch
API when direct clients or backend datagrams participate. This mechanism
does not recreate closed connections or capture host networking, process
memory, the exact time left on timers or changes to network configuration.

## Recording virtual traffic

Enable the optional `network` feature of `wlk-record`. Assign each open
endpoint a stable ID. Keep it across descriptor duplications and never recycle
it on close. Serialize calls through `Recorder::send`, `recv` and `shutdown`
with the actual socket. These operations return the original result even if
capture fails. Check `export` before treating any run as replayable.

Give the bytes and the same limits to `SocketReplay::new`. Use `Channel::Tcp`
or `Channel::Udp` with the original ID. A replay must match the original
requests in order, including timestamps, flags and receive capacities. The
outer result reports divergence without consuming an event. The inner result
carries the original return or error. Check `is_finished` after the last
operation. The playback process needs no live sockets. A cloned cursor
advances independently.

Tapes contain plaintext data and control messages. The adapter accounts for
up to 128 KiB of control data per operation, including headers. Use authorized
test data and restrict access to exported files. This API captures a socket
conversation after setup. It excludes raw packets, connection setup and DNS.
It checks the order of socket operations independently of the host callback
cursor.

## Browser relay backend

`wlk-vnet-web` implements `Backend` over a worker-local transport: the
classic Wasmer WebSocket relay protocol (`Capabilities::classic`), an opt-in
extended relay protocol (`Capabilities::classic_fidelity`) that adds FIN versus
reset, UDP send errors, ICMP port-unreachable quotes, PTR and raw DNS and urgent
data, or a WISP provider (`Capabilities::wisp`, TCP and name resolution only). The
kernel keeps routes, namespaces, bind conflicts, local sockets, DNS handling and
accept-queue policy; the backend only moves bytes. Its queue and lifecycle rules
are in the [crate README](../../wlk/crates/vnet-web/README.md), the extended wire
format in [RELAY-FIDELITY.md](../../wlk/crates/vnet-web/RELAY-FIDELITY.md), and
browser embedding in [browser.md](browser.md).

## Node.js backend

The JavaScript SDK's bindings implement `Backend` for Node.js in
`lib/sdk/js/bindings/src/node_network.rs`, outside the kernel's workspace because
it is made of `node:net` and `node:dns`. A connection is a `PendingStream` until
Node has connected and then a `MemoryStream` pair, whose far end a task on the
JavaScript main thread copies to and from the `net.Socket`. It carries TCP and
host name lookups only. [sdk-and-cli.md](sdk-and-cli.md#python-and-javascript)
describes it.

## Current limitations

- `wlk-vnet-host` is Unix only. On a native client elsewhere the SDK's
  `Network::host()` and `NetworkPolicy::Host` return
  `CapabilityUnavailable`, and since `wasmer run` always asks for `host()`,
  `wasmer run` cannot start a WASIX program on Windows.
- No forwarding and no packets: there is no netfilter, no fragmentation and no
  path-MTU discovery (an unfragmentable send larger than the link MTU is
  `EMSGSIZE`, as Linux's local check), and no ICMP errors other than port and host
  unreachable (nothing forwards, so nothing expires a TTL).
- IPv4 broadcast sends pass the `SO_BROADCAST` checks but are not delivered.
- No route-change multicast notifications on netlink (`ip monitor` hears
  nothing).
- No IGMP or MLD messages, and no multicast to or from the host.
- `TCP_INFO` values are synthesized, and `SOCK_DESTROY` is unsupported.
- No `TIME_WAIT`: a closed socket's port is free at once.
- vsock has no datagram transport, and the host bridge carries no seqpacket.
- SCTP never leaves the machine and does not model heartbeats, failover, PR-SCTP,
  stream reconfiguration, AUTH or ASCONF.
