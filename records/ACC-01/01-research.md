# ACC-01 · Research: many paused worlds, one inference server

## Problem

During a rollout, tens of thousands of worlds wait for a model at the same time. The model runs in vLLM or SGLang. Both servers do continuous batching themselves, so the client's job is to keep the server's batch full without opening 30,000 sockets, and to give each answer to the world that asked. The bridge must also survive an overloaded server without losing a request or running one twice.

## What I searched

On base `3716e2d6`: `git grep -i "openai|vllm|sglang"`, `git grep "hyper::|hyper_util::|reqwest::"`, `git grep "async_pool|AsyncPool"`, the crates under `vendor/wasmer-next/wlk/crates/` and `vendor/wasmer-next/lib/`, and the register rows for sections 6 and 20.

| Found | Why it does not fill the gap |
| --- | --- |
| INT-01 `wasmer_rl/fusion_http.py` | A server for the SandboxFusion API. It receives calls, it does not make them. |
| AGT-22 `wasmer_rl/cassette.py` | One blocking HTTP call at a time with an fsync per call. Its rule for unknown outcomes (do not resend) is reused here. |
| INT-03 `wasmer_rl/verl.py` | A tool inside veRL. veRL owns the inference client. |
| `wasmer-world` `Pool`, `PoolAdmission` | Runs CPU steps on threads. Nothing waits on a network answer. |
| `wlk-wait` | Readiness queues inside the kernel, not request and reply. |
| `reqwest` 0.13.5 | Already in `vendor/wasmer-next/Cargo.lock` and used by the CLI, package and backend clients. Reused. |

No client for an inference server exists.

## Reference followed

The official OpenAI Python SDK, version 3.71.0, which is installed on this Mac. I read `types/completion.py`, `types/completion_choice.py`, `types/chat/chat_completion_chunk.py`, `_constants.py` and the retry code in `_base_client.py`. From it come the base URL that ends in `/v1`, the response shapes, `retry-after-ms` before `retry-after` (seconds or an HTTP date), the first delay of 0.5 s, the longest computed delay of 8 s, and giving up when the server asks for a delay above 120 s.

One rule differs on purpose. The SDK also resends after a timeout, a dropped connection or a 500. The server may already have run that request, so a resend can run it twice. The bridge does not resend in those cases.

**Not checked against the servers.** The brief allows no calls to outside services and neither server is installed here. What I say about vLLM and SGLang below (a list of prompts, `choices[].index` naming the prompt, stopping work when the client disconnects, a 5 s idle connection limit in uvicorn) is from general knowledge. It was not checked against their current source or documentation.

## Design

A new crate, `vendor/wasmer-next/lib/inference-bridge`, package `wasmer-inference-bridge`.

- **Where it lives.** The task suggested `wlk/crates/`. That workspace is the sealed kernel and its lockfile has no HTTP client. The `wasmer-next` workspace already locks `reqwest`, `tokio` and `serde_json`, and there the tests can use real `wasmer-world` worlds.
- **Parking.** `Bridge::submit` puts a request in an ordered queue and returns a `Ticket`. A semaphore limits requests that are queued or running. When it is full, `submit` waits. A parked request is a queue entry and a small reply slot, not a socket or an HTTP task.
- **Sending.** One dispatcher waits for a free place in the server batch (`max_in_flight` prompts), then takes the oldest request and any that directly follow it with the same parameters, up to `max_batch`. They go out as one `/completions` call with a list of prompts. Before it takes them it yields to the scheduler once, so that places freed by answers that ended together are used together. It never waits on a timer. Chat has no list form, so each chat request is its own call.
- **Mapping.** `choices[].index` selects the world. Shared calls are always streamed, so a world resumes when its own answer ends, not when the slowest one does.
- **Streaming.** Text is added to the world's reply slot. A slow reader gets several tokens at once, never out of order, and cannot hold up its neighbours or grow a token queue.
- **Cancel.** Dropping a `Ticket` removes a queued request at once. If it is already sent, the HTTP call is closed when every world in it is gone.
- **Failures.**

| What happened | Did the server run it? | Action |
| --- | --- | --- |
| 429 or 503 | No, it refused | Pause all sending for the server's delay, then resend in the original order. After `max_retries` refusals, or a delay above 120 s, return the error |
| Could not connect | No | Same, with the computed delay |
| 400, 413 or 422 on a shared call | No, it was invalid | Send each prompt alone, so one bad prompt fails only its own world |
| Other status, dropped connection, broken stream | Unknown | Error to the world, no resend |
| Deadline passed | Unknown | `Timeout` to the world, no resend |

## Alternatives rejected

- **One HTTP task per world.** This is the baseline in the benchmark. It needs a socket per world, and macOS has 16,384 temporary ports per destination.
- **A fixed wait to fill a batch.** Tried with 1 ms at 30,000 worlds, 3 runs each: 961 to 988 HTTP calls, but 8,495 to 8,767 answers/s. Yielding once gave 1,944 to 2,230 calls and 9,944 to 10,017 answers/s. Neither gave 13,743 to 15,379 calls and 9,588 to 10,075 answers/s. Yielding once was kept.
- **A channel per world for tokens.** It is either unbounded or lets one slow world stall the others in its call.

## Expected blast radius

Additive: one new crate and one workspace member line. No engine, kernel or SDK file changes. Risks: resending something that already ran, giving an answer to the wrong world, and memory growth when the server is slow. The tests target these three.
