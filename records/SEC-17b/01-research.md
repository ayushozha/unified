# SEC-17b · Research: a pentest scope policy for guest networking

## Problem

Anchrix runs an AI agent's commands against an approved pentest scope. Unified can be the default sandbox for target-facing work only if every guest connection, bind and DNS question is held to that scope. SEC-17a gave the namespace hook what it needs to see: the transport, plus netlink and packet sockets at creation. Nothing yet decides with it. The only embedder policies in the tree are an allow list in the CLI (`--net-allow`) and the SDK `Policy` layer. Neither has the shape Anchrix approves:

- `allowHosts` / `denyHosts` of `{host, includeSubdomains}`
- `allowCidrs` / `denyCidrs`
- `notBefore` / `notAfter` in milliseconds
- techniques
- the SHA-256 of the exact approved document

Neither pins DNS answers. Neither blocks cloud metadata or the IPv6 encodings of IPv4. Neither reports structured denial events.

## What exists

- `wlk_vnet::NetworkPolicy` (`vnet/src/api.rs`) has these hooks: `allows_transport`, `allows_socket`, `allows_domain`, `resolved_domain`, `allows_netlink` and `allows_packet`. The namespace calls them before routing and before host NAT (`vnet/src/net.rs::admit`). Raw IP, ICMP, SCTP and vsock are refused whenever any policy is installed.
- The namespace DNS server (`vnet/src/dns.rs`) asks `allows_domain` for every question and reports answers with `resolved_domain`. Port 53 on the configured DNS server is admitted as DNS only even when the policy refuses it.
- `wlk-policy` holds the package and launch permission manifest. It already depends on `serde`, `serde_json` and `sha2`. It is the natural home and needs no new third-party dependency; only the in-tree `wlk-vnet` is added.

## Options compared

1. **Extend the SDK `Policy` layer.** It sees names through SNI sniffing. But it is a wrapper outside the namespace, it is Unix only, and a guest reaching an address directly bypasses its name rules. Rejected as the enforcement point.
2. **A policy in the CLI.** This would tie enforcement to one launcher, and Anchrix spawns its own sidecar. Rejected.
3. **A `NetworkPolicy` implementation in `wlk-policy` (chosen).** It is the same hook every embedder (CLI, SDK, sidecar) already installs, it runs inside the namespace for every transport, and it can be tested on a real `wlk_vnet::Net` with no host network.

## Design

- `ScopePolicy::new(bytes, sha256, options)` takes the exact approved bytes and their digest.
  - Any digest difference refuses.
  - A document that is not a JSON object refuses.
  - Unknown or duplicate keys refuse, and so do bad CIDRs, addresses written as hosts, and glob syntax.
  - The digest is checked once, when the policy is made: the verified bytes are kept immutably with the rules compiled from them, so a per-call rehash could never differ and would only cost time (16 µs per decision for an 80 KB document in a first measurement). The time window is rechecked on every call.
- Addresses are canonical before any rule applies. IPv4-mapped, IPv4-compatible and NAT64 well-known (`64:ff9b::/96`) IPv6 addresses are judged as the IPv4 address they carry.
- These classes can never be granted:
  - unspecified, link-local and multicast
  - broadcast
  - cloud metadata (`169.254.169.254`, `fd00:ec2::254`, `100.100.100.200`, `192.0.0.192`)
  - IPv6 transition prefixes (6to4, Teredo, local NAT64, site-local)
  - the embedder's host aliases, such as the gateway that reaches the host's loopback
- Guest loopback stays the guest's own.
- Deny rules beat allow rules. A host rule admits only addresses that a DNS answer for that name gave the guest in this session (pinning), so a name never admits an address learned elsewhere. An address answered for both an allowed and a denied host is refused.
- UDP needs the technique `udp`, binding beyond loopback needs `listen`, `AF_NETLINK` needs `netlink`, and `AF_PACKET` needs `packet-capture`. Raw IP and ICMP stay refused.
- Port 53 on the namespace's own DNS servers is refused without a denial event, so the network admits it as DNS only and each name is judged by `allows_domain` (EC-133).
- Every refusal becomes a `Denial` with these fields: `seq`, `timeMs`, `operation`, `reason`, `transport`, `address`, `port`, `hosts` and `policySha256`. Each goes to a bounded queue, with a drop counter, and to an optional sink called outside the locks.

## Blast-radius hypothesis

- The change is additive: a new module and a new in-tree dependency of `wlk-policy` on `wlk-vnet`. No existing behaviour changes.
- Risk is in decision correctness, which adversarial tests cover, and in per-call cost from the digest recheck and the linear rule scans, which Gate 3 measures with a large document.
