# SEC-20a · Research: a DNS and resolver firewall for the scope policy

## Problem

SEC-17b pins DNS answers and admits host rules only at pinned addresses. A guest can still route around the namespace resolver:

- **Its own resolver.** Plain DNS to any in-scope address (UDP or TCP port 53), DNS over TLS or QUIC (853), mDNS (5353) or LLMNR (5355). The answers never pass `allows_domain`, and the queries can carry data out.
- **DNS over HTTPS** to a public resolver (`1.1.1.1`, `8.8.8.8`, `dns.google`, `mozilla.cloudflare-dns.com` and others) on port 443. This works whenever a broad scope CIDR or a subdomain rule happens to cover the resolver.
- **DNS rebinding.** An allowed name such as `app.target.example` is answered with `10.0.0.5`, `127.0.0.1` or a metadata address. Pinning would then admit an internal address the approved scope never named. Hard blocks already stop metadata and link-local, but not RFC 1918, shared (100.64/10), benchmark (198.18/15) or unique-local IPv6 ranges.

## What exists

- `ScopePolicy` (`crates/policy/src/scope.rs`) holds these: canonical address handling, hard blocks, `check_connect`, `check_domain`, `resolved_domain` pinning, and `ScopeOptions::dns_servers`, so the namespace resolver at 10.0.2.3:53 is admitted as DNS only.
- `wlk-vnet`'s DNS server (`vnet/src/dns.rs`) asks `allows_domain` for every question and reports answers through `resolved_domain` before replying.

## Options compared

1. **Inspect DNS payloads or TLS SNI on every flow.** This would catch DoH to unknown resolvers. But it needs a parser on the hot path, it does not see encrypted ClientHello, and it belongs in the SDK layer, not the namespace hook. Deferred.
2. **Refuse by port, well-known address and well-known name, and filter answers before pinning (chosen).** It is cheap, has no parser, and closes the common bypasses. An exact rule can still grant a resolver when the engagement needs one.

## Design

- **Resolution ports.** Ports 53, 853, 5353 and 5355 on any address other than the namespace's own DNS servers are refused with `resolver_refused`. The technique `direct-dns` lifts this, and the destination must still be in scope.
- **Public resolver addresses.** These are checked after canonicalisation, so `::ffff:8.8.8.8` and `64:ff9b::101:101` are caught too. They are refused on every port unless a single-address `allowCidrs` entry (`/32`, or `/128` written as mapped IPv6) names them. A broad block such as `0.0.0.0/1` does not.
- **DoH and DoT host names, and their subdomains.** These are refused as DNS questions unless an `allowHosts` entry is that exact name. A subdomain rule such as `google` or `com` does not grant them.
- **Rebinding guard.** An answer for an allowed name is pinned only if it is public, or if `allowCidrs` covers it. Private, shared, loopback, benchmark, unique-local and hard-blocked answers are not pinned. Each one is logged as a `rebinding_refused` denial that carries the address and the name.

Hard blocks are still checked first, so multicast mDNS stays `hard_blocked_multicast`.

## Found while testing

`Cidr::parse` checked a mapped IPv6 CIDR's prefix against the IPv4 maximum after canonicalising, so `::ffff:1.1.1.1/128` (one address) was rejected. The prefix is now checked against the family as written, then reduced by 96.

## Blast-radius hypothesis

- The changes stay inside `ScopePolicy`. Two existing behaviours change:
  - A connect to an in-scope address on a resolution port is refused.
  - A private answer for a host-rule name is no longer pinned.
- Both are intended. One SEC-17b test that used port 53 to show `udp_not_allowed` now uses port 443.
- Cost is a few more set lookups per decision, which Gate 3 measures against the SEC-17b base.
