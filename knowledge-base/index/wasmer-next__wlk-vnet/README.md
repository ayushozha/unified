# Crate Index: `wlk-vnet` (`vendor/wasmer-next/wlk/crates/vnet`)

- **Source tree:** `wasmer-next` · **Files:** `34` · **Lines:** `37984` · **Functions:** `1772` (`368` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/addr.rs` | 98 | 7 (7) | — | Address helpers shared by the port tables and sockets. |
| `src/allocations.rs` | 63 | 7 (1) | `unsafe`, `panics` | Per-thread allocation accounting for warmed data-path regressions only. |
| `src/api.rs` | 1362 | 138 (5) | — | The interface between the kernel's socket layer, a network namespace and its backend. |
| `src/bpf.rs` | 977 | 39 (15) | `panics` | Classic BPF socket filters (`net/core/filter.c`): `SO_ATTACH_FILTER` checks a program as |
| `src/cmsg.rs` | 430 | 19 (8) | `panics` | Control messages of IP sends: `udp_cmsg_send`, `ip_cmsg_send` and `ip6_datagram_send_ctl`. |
| `src/dns.rs` | 1189 | 58 (5) | `locks`, `panics` | The namespace's DNS server ([`NetConfig::dns_server`]), slirp's 10.0.2.3: a host on the |
| `src/endpoint/bind.rs` | 140 | 11 (4) | `locks`, `panics` | Owned optional bind admission. Provider operations remain outside namespace locks. |
| `src/endpoint/bind_tests.rs` | 918 | 58 (0) | `locks`, `panics` | Real namespace/port-table admission tests with a deliberately pending provider lease. |
| `src/endpoint/pending.rs` | 230 | 27 (3) | `locks`, `panics` | A reserved TCP factory attempt. It enters ordinary Remote state before the unlocked |
| `src/endpoint/runtime.rs` | 839 | 36 (15) | `locks`, `panics` | Namespace-local groups and publication custody. Only explicit socket operations and |
| `src/endpoint/selected_tests.rs` | 1108 | 58 (0) | `locks`, `panics` | Selected UDP resource mutation and ingress tests. |
| `src/endpoint/tests.rs` | 1711 | 88 (1) | `locks`, `panics` | A framed driver between two independent namespaces. The broker owns only scoped |
| `src/endpoint.rs` | 828 | 62 (14) | `locks`, `panics` | Optional namespace-scoped transport for local-unicast TCP/UDP endpoints. |
| `src/errors.rs` | 144 | 7 (5) | `panics` | Shared backend UDP error state, following Linux net/ipv4/udp.c:__udp4_lib_err |
| `src/icmp.rs` | 2171 | 89 (23) | `locks`, `panics` | ICMP: the kernel's own (`net/ipv4/icmp.c`, `net/ipv6/icmp.c`: echo replies, errors handed |
| `src/iface.rs` | 2047 | 97 (61) | `locks`, `panics` | Interfaces, addresses and routes of a namespace. These are plain tables: no frames move |
| `src/lib.rs` | 60 | 0 (0) | — | Socket-level network, one per network namespace: port tables, interfaces and routes, |
| `src/mcast.rs` | 1556 | 59 (21) | `panics` | Multicast: a socket's multicast options and group memberships (`do_ip_setsockopt`'s and |
| `src/net.rs` | 1987 | 112 (51) | `locks`, `panics` | A network namespace: port tables, interfaces and routes, the backend, and publishing. |
| `src/opts.rs` | 986 | 35 (24) | `panics` | Socket options shared by TCP and UDP sockets (`sk_setsockopt`/`sk_getsockopt`, |
| `src/ports.rs` | 717 | 40 (18) | `panics` | Port tables: which local addresses and ports the sockets of a namespace hold. |
| `src/provider.rs` | 181 | 7 (5) | — | Optional controls for the provider carrying a namespace's external socket traffic. |
| `src/queues.rs` | 157 | 5 (4) | — | In-process rollback of paused, fixed-topology virtual network namespaces. |
| `src/ratelimit.rs` | 329 | 13 (2) | `panics` | The rate limits of the ICMP messages a namespace sends (`net/ipv4/icmp.c`, |
| `src/raw.rs` | 210 | 7 (4) | — | Raw sockets of every protocol (`net/ipv4/raw.c`, `net/ipv6/raw.c`), as far as a network of |
| `src/recvq.rs` | 281 | 19 (11) | — | A TCP receive queue and its urgent mark, as `tcp_recvmsg`, `tcp_recv_urg`, `tcp_poll` and |
| `src/sctp/options.rs` | 966 | 24 (3) | `panics` | The `SOL_SCTP` options (`sctp_setsockopt`, `sctp_getsockopt`). A `getsockopt` value |
| `src/sctp/tests.rs` | 969 | 33 (0) | `panics` | SCTP sockets in one namespace and across a veth. |
| `src/sctp.rs` | 2576 | 107 (5) | `locks`, `panics` | SCTP sockets (`net/sctp/socket.c`) whose associations stay inside the machine. |
| `src/stream.rs` | 822 | 69 (29) | `locks`, `panics` | In-memory TCP connection between two sockets of one namespace. |
| `src/sync.rs` | 16 | 2 (0) | `locks` | Locks that a host panic does not wedge, as the kernel's: a panic in one syscall poisons the |
| `src/tcp.rs` | 3433 | 146 (10) | `locks`, `panics` | TCP sockets: binding, listening with accept and SYN queues, connecting inside the namespace |
| `src/tests.rs` | 4928 | 192 (1) | `locks`, `panics` | Socket-level tests against a loopback-only namespace. |
| `src/udp.rs` | 3555 | 101 (13) | `locks`, `panics` | UDP sockets: datagrams move directly between the receive queues of a namespace's sockets; |
