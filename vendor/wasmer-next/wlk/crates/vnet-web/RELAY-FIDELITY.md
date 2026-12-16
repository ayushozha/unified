# Classic relay fidelity v1

The stock relay is the `virtual-net` crate's `RemoteNetworkingServer` from the
Wasmer v1 runtime (wasmerio/wasmer). `Capabilities::classic` speaks its protocol
unchanged and keeps its limits. `tests/classic_wire.rs` pins that protocol, and
the extension records below, as golden bytes captured from the relay's own record
types; it is the reference for the wire format.

`Capabilities::classic_fidelity` adds the records below. Select it out of band,
only with a provider that implements them. It is a host transport extension,
never a guest ABI change. There is no negotiation or fallback against old
servers: their enum decoder would reject the new records.

## Wire format

Legacy requests and responses keep every existing tag and layout, including
Closed (response 6) meaning TCP FIN only and ReceivedFrom (2) preserving empty
UDP datagrams. New records use bincode legacy little-endian fixed integers, u64
lengths and IDs, and serde's binary `IpAddr` representation. The largest whole
message is 1 MiB; an unknown version or operation, trailing bytes and invalid
errnos are protocol errors.

| Direction | Record, in wire order |
| --- | --- |
| request | u32(4), u32(version=1), u32(op=0), u64(request), u64(socket), Vec<u8>(urgent byte) |
| request | u32(4), u32(1), u32(op=1), u64(request), IpAddr(reverse address) |
| request | u32(4), u32(1), u32(op=2), u64(request), Vec<u8>(complete DNS query) |
| response | u32(7), u32(1), u32(op=0), u64(socket), i32(Linux reset errno) |
| response | u32(7), u32(1), u32(op=1), u64(socket), i32(Linux UDP send errno) |
| response | u32(7), u32(1), u32(op=2), u64(request), u32(TTL), u32(answer=0), String(PTR name) |
| response | u32(7), u32(1), u32(op=2), u64(request), u32(TTL), u32(answer=1), Vec<u8>(DNS response) |
| response | u32(7), u32(1), u32(op=3), u64(socket), Vec<u8>(last byte urgent) |
| response | u32(7), u32(1), u32(op=4), u64(socket), SocketAddr(quoted destination), Option<SocketAddr>(offender), Vec<u8>(quoted payload) |

SendUrgent receives the ordinary Sent/SendError reply. The driver sends the
marked byte alone after acknowledgments for all preceding bytes; following data
waits for its acknowledgment. Incoming urgent records may carry a prefix before
their last, urgent byte. Ordinary and urgent records share one ordered stream and
bounded receive slot. `vnet::RecvQueue` owns `MSG_OOB`, `SO_OOBINLINE`,
`SIOCATMARK` and `POLLPRI`.

## Test relay

`tests/wasix/browser/network-server.mjs` implements the extension for the
browser suite. It uses real loopback TCP/UDP services, deterministic A/AAAA/PTR/TXT
answers, host UDP send failures, real fixed-port publications and a bounded
Python urgent-data helper (`network-urgent.py`) over real localhost TCP sockets,
which forwards `MSG_OOB` and reads inline with `SIOCATMARK` before every one-byte
read. It reports a real Linux connected-UDP `ECONNREFUSED` with its destination
and quote in op 4, separately from local send failures. Its DNS answers are
fixed and do not stand in for a production resolver.

## Provider requirements

The stock server implements none of the extension. A fidelity provider, or a
stock server extended to be one, must:

1. Add the extension envelopes to `MessageRequest`/`MessageResponse` (in
   `virtual-net`'s `meta.rs`) without renumbering existing variants, accept or
   emit them only when fidelity is configured, and advertise capabilities
   accordingly.
2. On TCP EOF (`RemoteAdapterSocket::drain_reads_and_accepts`, the `Ok(0)` arm),
   emit Closed once, stop read polling and keep the writable half until local
   close. On host `ECONNRESET`, emit Reset(`ECONNRESET`), not Closed, after the
   data already read. Other host errors keep their Linux errno. Transport loss
   stays `ECONNABORTED` in vnet-web. Authorities: `net/ipv4/tcp.c`
   (`tcp_recvmsg_locked`, `tcp_poll`, `tcp_shutdown`, `tcp_close`) and
   `net/ipv4/tcp_input.c:tcp_reset`.
3. Emit ReceivedFrom for zero-length UDP datagrams (zero is a length, never EOF,
   `udp_recvmsg`). Emit DatagramError for host send failures, even with reserved
   request ID 0, without terminating the endpoint (`udp_sendmsg`). For real ICMP
   port-unreachable notifications emit op 4 with the quoted destination, offender
   (port 0) and payload; never label a local send error or WebSocket failure as
   ICMP. This needs a host source of error quotes (`IP_RECVERR`/`IPV6_RECVERR`
   with `recvmsg(MSG_ERRQUEUE)`, or a connected host UDP socket where the
   offending tuple is unambiguous); do not infer the destination from the latest
   send on an unconnected multi-peer socket. vnet-web matches the quote against
   the current connected peer and applies Linux `udp_err`: a hard error becomes
   `sk_err` on connected sockets, or with `RECVERR` also on unconnected sockets
   and in the bounded error queue; a consumed `sk_err` affects one send or recv.
4. Serve reverse lookups with `getnameinfo` and raw-forward queries with the
   configured resolver, bounding packets to 65535 bytes and preserving DNS status,
   identifier and question. Failures use the existing failed-request response so
   pending callbacks finish once.
5. Use the existing BindUdp for fixed host UDP publication: preserve source
   addresses and empty payloads, send replies through the same bound socket, close
   on the final endpoint or publication reference, and drop arrivals until a
   socket is attached. Publication bind failures go to `take_publication_error`,
   never to the guest's `bind` or `listen`.
6. Forward urgent writes with `send(MSG_OOB)`, keeping `EAGAIN` until `POLLOUT`.
   For reads, set `SO_OOBINLINE` on the host socket, watch `POLLPRI`, check
   `SIOCATMARK` before each read and split at the urgent byte, emitting one
   ordered Urgent record at the mark and ordinary Data elsewhere, with bounded
   reads and queues (as `vnet-host`'s reactor does; Linux `tcp_recv_urg`,
   `tcp_ioctl`, `tcp_poll`, `tcp_sendmsg_locked`). Never substitute ordinary
   writes for `MSG_OOB`.

Port-zero publication needs no server change: it uses the existing classic
Socket/GetAddrLocal request (tag 1, operation 25, `Some(request)`) and the
ResponseToRequest/SocketAddr reply (tag 0, response 8) after the bind or listen
acknowledgment, which the stock server implements for TCP listeners and UDP
sockets. Embedders call `WebBackend::publish_resolved` or
`publish_datagram_resolved` on a task worker and keep polling the I/O driver; a
cancelled wait drops the provisional handle and closes a late bind, and failure or
disconnect resolves the waiter as an embedder error. Synchronous `Backend`
publication keeps rejecting port 0 and never exposes an unresolved
`Publication::host_addr`. Attach a returned UDP pair with
`Net::publish_udp_endpoint`, or use `Net::inbound_sink` for the TCP destination.

## Limits

- No production relay deployment implements the extension.
- There is no record for a native listen backlog, and no ICMP record other than
  port unreachable.
- WISP is a separate provider (`Capabilities::wisp`): a `Transport` over the SDK's
  WISP session that advertises only TCP and DNS. SDK service-worker HTTP framing
  stays in the SDK.
