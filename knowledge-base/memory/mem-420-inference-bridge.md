# ACC-01 · Park worlds on one inference server

`wasmer-inference-bridge` (`vendor/wasmer-next/lib/inference-bridge`) queues requests from many worlds and sends them to one OpenAI-compatible server. `Bridge::submit` returns a `Ticket`; dropping it cancels the request. Text and token prompts with equal parameters share HTTP calls.

- Resend only what the server did not run: 429, 503 or a failed connection. After a timeout, a cut connection or a 500 the world gets an error.
- Always stream a shared call, or every world waits for the slowest prompt.
- Yield once to the scheduler before filling a call. In a trial this cut HTTP calls from about 14,500 to about 2,100 per 30,000 requests. Waiting 1 ms on a timer cut them further but cost 12 to 15% of throughput.
- A plain client behind a semaphore of the same size is the honest baseline. It matched or beat the bridge on throughput (9,208/s against 8,873/s at 30,000 worlds) and memory (2,262 against 3,482 bytes per world). The bridge made 15 times fewer HTTP calls and used 37% less client CPU.
- One socket per world fails on macOS: about 14,000 of 30,000 requests were lost.

[Measured results](../../records/ACC-01/02-experiment-and-benchmark.json) come from a local stand-in server. Real vLLM, SGLang and GPUs were not measured, and the wire format was not checked against them.
