# SEC-17b · Blast radius

## What changed

- New module `wlk_policy::scope` with `ScopePolicy`, a `NetworkPolicy` built from the exact approved JSON bytes and their SHA-256.
- `wlk-policy` now depends on the in-tree `wlk-vnet`; both lockfiles gain only that edge (and `wlk-abi` for tests). No third-party dependency was added.
- `scope_bench` example and a `SEC-17b` entry in `benchmarks/security/egress_scope.py`, which also lets a lint check pass on its exit status.

## Who is affected

Nobody until an embedder installs `ScopePolicy`. The SEC-17c sidecar will install it. The existing manifest API is unchanged.

## Measured cost

See `02-experiment-and-benchmark.json` (x86-64 Linux under WSL2, 5 rounds of 20,000 samples). Times are `connect()` admission p50 / p95 / p99, with the policy running and no backend:

| Case | Time |
| --- | --- |
| Allow-all hook | 78 / 86 / 99 ns |
| Scope policy (5 rules), allowed by CIDR | 129 / 144 / 163 ns |
| Scope policy (5 rules), allowed by pinned host | 154 / 178 / 254 ns |
| Scope policy (5 rules), denied out of scope | 156 / 212 / 382 ns |
| 2,002 rules, allowed by CIDR | 784 / 898 / 1108 ns |
| 2,002 rules, allowed by pinned host | 1838 / 2133 / 3107 ns |

The first version re-hashed the document on every decision. That cost 16 µs per decision for the 80 KB document and could never find a mismatch, because the verified bytes are immutable. It was replaced by one check at construction. The time window is still checked on every call.

## Edge cases found

- **EC-133:** the namespace's own DNS traffic reaches the policy first. Without `ScopeOptions::dns_servers` every lookup would log a spurious `udp_not_allowed` denial.
- **EC-134:** a host rule admits only addresses that DNS answered for it in this session, and an address shared with a denied host is refused.
- The test suite also found that serde accepts a struct written as a JSON array, so `[]` parsed as an empty policy. Only a JSON object is now accepted.

## Not covered here

Refusing guest DoH and other resolvers, and rebinding to private ranges, are SEC-20a. End-to-end WASIX guests and the sidecar are SEC-17c.

## Revert

`git revert -m 1 <merge_sha>`.
