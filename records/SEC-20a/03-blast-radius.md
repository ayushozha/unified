# SEC-20a · Blast radius

## What changed

`ScopePolicy` now does four more things:

- It refuses resolution ports (53, 853, 5353 and 5355) except on the namespace's DNS servers, unless the policy has the `direct-dns` technique.
- It refuses well-known public resolver addresses unless a single-address CIDR names them.
- It refuses DoH and DoT names unless an exact host rule names them.
- It never pins private, loopback or blocked answers for allowed names. Each one becomes a `rebinding_refused` denial.

`Cidr::parse` now checks a mapped IPv6 prefix against IPv6 bits.

## Who is affected

`ScopePolicy` has no embedder yet; the SEC-17c sidecar will be the first. One SEC-17b test used UDP port 53 to show `udp_not_allowed`. It now uses port 443, because port 53 is `resolver_refused`.

## Measured cost

SEC-17b base against this branch, p50 / p95 / p99 (`02-experiment-and-benchmark.json`):

| Operation | Base | Candidate |
| --- | --- | --- |
| connect, allowed by CIDR, 5 rules | 128 / 134 / 149 ns | 147 / 164 / 283 ns |
| connect, allowed by pinned host, 5 rules | 150 / 162 / 230 ns | 174 / 189 / 279 ns |
| allows_domain, allowed, 5 rules | 74 / 80 / 87 ns | 91 / 103 / 121 ns |
| allows_domain, denied, 5 rules | 186 / 207 / 299 ns | 205 / 258 / 410 ns |
| connect, pinned host, 2,002 rules | 1932 / 2048 / 2518 ns | 1831 / 2056 / 3009 ns |
| allows_domain, allowed, 2,002 rules | 1798 / 1957 / 2196 ns | 1584 / 1819 / 2793 ns |

Two regressions were caught by earlier runs of this harness and fixed before this one:

- Building a `HostRule` for each resolver name made `allows_domain` 5 times slower (69 to 360 ns).
- `strip_suffix` in the rule scan raised a 2,002-rule pinned-host decision from 1.78 to 3.08 µs.

## Edge cases

EC-135 covers guest resolvers and DoH. EC-136 covers rebinding.

## Not covered

- Resolvers that are not on the built-in list but sit inside a broad scope.
- DoH fronted by an in-scope host: there is no SNI inspection.
- Data encoded in subdomain labels of allowed names. These queries still go through the namespace resolver, and every one is judged by `allows_domain`.

## Revert

`git revert -m 1 <merge_sha>`.
