# ACC-01 · Blast radius

**Real vLLM, real SGLang and real GPUs were not measured.** Every number below comes from a local stand-in server.

## What changed

- New crate `wasmer-inference-bridge` in `vendor/wasmer-next/lib/inference-bridge`, and one member line in `vendor/wasmer-next/Cargo.toml`.
- A benchmark script, `benchmarks/wlk/inference_bridge.py`.
- No engine, kernel or SDK file changed. `Cargo.lock` gains no new package version.

## Who is affected

Nobody until an embedder creates a `Bridge`. The Python SDK does not use it yet.

## Measured cost

Five rounds on a contended Mac. The stand-in can answer at most 10,240 prompts per second. "Semaphore" is a plain `reqwest` client limited to 256 calls; "naive" has no limit.

| 30,000 worlds asking at once | Bridge | Semaphore | Naive |
| --- | ---: | ---: | ---: |
| Answers per second | 8,873 | 9,208 | 876 |
| Lost requests per round (median) | 0 | 0 | 13,986 |
| HTTP calls accepted | 1,964 | 30,000 | 16,115 |
| Client CPU seconds | 1.18 | 1.86 | 12.62 |
| Memory per parked world, `ri_phys_footprint` | 3,482 B | 2,262 B | not comparable, about a third of the worlds failed |
| Memory per parked world, RSS | 3,501 B | 2,286 B | not comparable |
| Latency p50 / p95 / p99 | 1.74 / 3.23 / 3.36 s | 1.57 / 3.08 / 3.23 s | 7.12 / 9.67 / 11.13 s, answered requests only |

**The bridge does not beat the semaphore client on throughput or memory.** It is 3.6% slower and uses about 1.2 KB more per world, close to the extra copy of the 1 KB prompt that waits in its queue. Its gains are 15 times fewer HTTP calls and 37% less client CPU, plus the retry, cancel and mapping rules that the plain client lacks. Fewer calls should also save work in a real server, but that was not measured.

For one request at a time, the bridge took 1,388 µs at p50 and the plain client 1,364 µs.

## Known limits

- A broken shared connection ends up to 32 worlds with an error, not one (EC-428). `max_batch: 1` avoids this.
- Cancelling one world of a shared call does not free its place until the server finishes the prompt (EC-429).
- Requests with different parameters do not share calls. If they alternate in the queue, no calls are shared.
- Chat requests are never shared, because the API has no list form.
- Token usage, reasoning text and more than one answer per prompt are not supported.
- One bridge talks to one server.

## Edge cases found

EC-420 to EC-429 in `knowledge-base/blast-radius-and-edge-cases.md`.

## Revert

`git revert -m 1 <merge_sha>`. Not rehearsed.
