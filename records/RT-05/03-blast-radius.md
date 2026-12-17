# RT-05 · Bound the wait between priority and batch requests

The local worker grants up to three latency-sensitive requests before a waiting batch request. The server classifies work through per-request ASGI state. Both lanes share worker capacity, memory checks and the queue limit.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Two ordered lists hold one future per waiter. Removing a cancelled request and granting a queued slot are constant-time operations. The wait bound covers both lists. The service reads bodies only after admission. The benchmark retains measurements across both paths. Final physical footprint and RSS were 45,810,264 and 60,866,560 bytes, then 46,596,720 and 61,620,224 bytes. |
| Determinism and branch isolation | Scheduling | Each lane keeps arrival order. If both have work, three urgent grants are followed by an ordinary grant. A caller cancelled just after wakeup passes the grant to the next waiter. |
| Security and escape surface | Security | Only a literal True in application-owned request state selects priority. No priority header, payload property or query switch is accepted. Trusted middleware must classify each request independently. |
| Cross platform parity | Platform | The Python loop and WASIX jobs were exercised on macOS arm64. Linux x86_64 and arm64 are unmeasured. |
| Compiler tier compatibility | Compiler | The change is in Python request dispatch. Five arithmetic responses were also verified with a real local release guest. |
| Api and abi stability | API | The route and request fields are unchanged. With no classification, queued jobs retain ordinary arrival order. No reservation or preemption is implied. |
| Hot path latency impact | Queue delay | The urgent median dropped from 2.07 to 0.95 ms. The batch median grew from 0.79 to 2.08 ms. Overall throughput dropped 1.0%. These are echo route delays with a backlog. A preliminary burst of five real jobs hit a 503 under load. Both the traced rerun and the final real guest check passed with the ten second queue timeout unchanged. Warm p50 / p95 / p99 were 1,427,167 / 2,589,333 / 2,806,542 ns, then 1,436,875 / 2,612,500 / 2,898,375 ns. Throughput was 5640.37 and 5581.31 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- All 70 worker tests passed.
- All five passed on rerun. The last job waited 8.49 seconds for the slot.
- No Ruff findings.
- Ruff formatting passed.
- Queue ordering, all matched results and the real guest burst passed.

Queue timings exclude the network and use a synchronous echo runner. Ordinary jobs pay for shorter priority waits. A running job can still make new arrivals exceed their deadlines.
