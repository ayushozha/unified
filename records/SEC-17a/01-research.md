# SEC-17a · Transport-aware admission and socket-family refusal in the guest network

Part of SEC-17 (egress controls) and SEC-20 (DNS and egress firewall). Anchrix, a desktop agent for security work, will run target-facing commands in a Unified sidecar and needs every guest socket operation checked against an approved pentest scope. This first sub-feature gives the existing embedder hook the two things a scope policy cannot do without: the transport of each admission, and a say over socket families that carry no address.

## What exists today (base `05b588b8`)

- `vendor/wasmer-next/wlk/crates/vnet/src/api.rs` · `trait NetworkPolicy` (around line 916). The embedder hook: `allows_socket(addr, direction)`, `allows_domain(name)` and `resolved_domain(name, addrs)`. Its doc says it runs without locks, before local routing and host translation, and that raw IP, ICMP, SCTP and external vsock are refused while a policy is installed.
- `vnet/src/net.rs` · `Net::admit(addr, direction)` (line 600) calls `allows_socket` and keeps a narrow `Admission::DnsOnly` path for the namespace's own DNS server on port 53. `Net::admit_unfiltered_transport` (line 626) is the blanket refusal for the transports the hook cannot see.
- `vnet/src/tcp.rs` calls `admit` six times (bind, autobind, explicit bind admission, listen, connect, reconnect) and checks accepted peers with `allows_socket` directly (line 1930). `vnet/src/udp.rs` calls it nine times (bind, connect, `sendto`, corked sends, autobind, readmission).
- `vnet/src/dns.rs` · `serve` asks `allows_domain` for every question, including forwarded and local ones, and calls `resolved_domain` before answers reach the guest.
- `kernel/src/net.rs` · `Kernel::create_socket` (line 254) sends `AF_NETLINK` to `netlink_socket` and `AF_PACKET` to `packet_socket`. Neither asks the policy. Packet sockets only check `CAP_NET_RAW`, which a guest running as uid 0 has. Their link-layer I/O to the backend is refused under a policy (`backend_frames`), but the socket itself can be created and can read namespace-local frames. Netlink route sockets can change the namespace's addresses and routes.
- Implementors outside the kernel: `lib/cli/src/commands/run/machine.rs` (CLI `--net-allow` rules), `lib/sdk/native/src/wasix/mod.rs::DisabledNetwork`, and test policies. `lib/sdk/native` re-exports the trait as `NetworkRules` and installs it with `SandboxBuilder::network_rules`, straight into `NetConfig::policy`.
- `lib/sdk/native/src/net.rs` · `Policy` is a richer SDK layer (patterns, `on_connect` with transport, port and name), but its layers only run on Unix native clients and it is not the last word: it is a wrapper above the namespace, and its own redirects are re-checked with `allows_socket` by the namespace rules.

## Why that is not enough

1. A scope policy has to say "TCP to this host, but no UDP" (QUIC, DNS to outside resolvers, covert UDP). `allows_socket` does not say which transport asked.
2. The requirement denies netlink and packet capture unless the scope grants them. Today a policy cannot refuse either.

## Options compared

1. **Use the SDK `Policy` layer only.** It knows the transport, but it is not on the kernel's path for every family, it only exists on Unix native clients, and it cannot refuse netlink or packet sockets. Rejected as the enforcement point. The sidecar can still use it later for TLS SNI sniffing.
2. **Change `allows_socket` to take a transport.** Breaks every implementor (CLI, SDK, tests). Rejected by the additive-API convention.
3. **Add default trait methods (chosen).** `allows_transport(addr, direction, transport)` defaults to `allows_socket`, and `allows_netlink()` / `allows_packet()` default to `true`. Every existing policy keeps its behavior. TCP and UDP call sites go through `Net::admit_tcp` / `Net::admit_udp`, which pass the transport to `admit`. The kernel asks the namespace's policy through a new default method `Network::admission_policy()` before creating netlink or packet sockets.

Raw IP and ICMP are left as they are: refused whenever a policy is installed. Letting a scope policy enable them would need per-packet address checks in `raw.rs` and `icmp.rs`; those tools belong in the OS sandboxes Anchrix already plans for native tools.

## Design

- `api.rs`: `enum PolicyTransport { Tcp, Udp }`; three default methods on `NetworkPolicy`; `Network::admission_policy()` default `None`.
- `net.rs`: `admit` takes the transport and calls `allows_transport`; `admit_tcp`, `admit_udp`; `Net` implements `admission_policy`.
- `tcp.rs`, `udp.rs`: call sites renamed to `admit_tcp` / `admit_udp`; accepted peers use `allows_transport(..., Tcp)`.
- `kernel/src/net.rs`: `Kernel::admit_family` returns `EPERM` before `netlink_socket` / `packet_socket` when the namespace policy refuses.

## Pre-code blast-radius hypothesis

- Behavior is unchanged for every existing policy, because all new methods default to the old answers. Existing admission tests must pass unchanged.
- Cost: one extra virtual call per admission through the default method. Expected to be in the noise next to socket creation.
- No guest ABI change: refusals are the same `EPERM` the hook already returns.
- Revert: one merge commit.
