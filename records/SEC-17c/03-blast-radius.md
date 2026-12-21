# SEC-17c · Blast radius

## What changed
New crate `vendor/wasmer-next/lib/scope-sidecar` (binary `unified-scope`, wire protocol 1 in `PROTOCOL.md`) and its workspace member and lockfile entry. No existing crate changed. The Gate 3 harness can now export a workspace other than WLK.

## Who is affected
Anchrix's engine, which will spawn the binary. Nothing in Unified depends on it.

## Measured cost
Guest-observed TCP connect, p50 / p95 / p99 (`02-experiment-and-benchmark.json`):

| Path | Latency |
| --- | --- |
| Host network, no rules | 78.9 / 129.4 / 212.2 µs |
| Through the sidecar, allowed by ScopePolicy | 80.4 / 134.4 / 201.7 µs |
| Through the sidecar, refused | 7.8 / 14.4 / 39.4 µs |

## Found while testing
EC-137: the policy's sink keeps an event sender alive, so `unified-scope` hung after `bye`. The writer now stops at `bye`, `main` exits explicitly, and every e2e test asserts `serve` returns.

## Not covered
SNI or DoH fronted by an in-scope host; data in DNS labels of allowed names; DLP (SEC-20); raw IP and ICMP are never granted; Windows needs WSL2 (EC-138).

## Revert
`git revert -m 1 <merge_sha>`.
