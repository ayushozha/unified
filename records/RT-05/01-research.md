# RT-05 · Bounded priority at the loopback worker

## Existing behavior

The private main branch at 81d8d91 includes the original Python SDK and has no rl-python worker. The current feature branch adds `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/_admission.py::Admission.dispatch`, a bounded FIFO queue on a single asyncio loop. `fusion_server.py::create_app` already checks the host, media type and origin before taking a worker permit and reading the body. The RT and parallel domain chapters require long-tail latency and bounded admission. I found no existing priority mechanism in the SDK, benchmark dispatchers, ticket search or private PRs. The Rust binding and native pool are separate.

## Design

Give a trusted embedding application the option of setting a per-request flag on the ASGI scope. HTTP headers, body fields and query parameters cannot choose the lane. Preserve the default first-in, first-out behavior, the shared queue ceiling, the existing memory guards and the timeout. A full worker never evicts a waiting request. Service up to three latency-sensitive waiters, then one waiting batch request. Preserve arrival order within each lane. Do not preempt guest execution.

Use the ordered wait list pattern from AnyIO's asyncio CapacityLimiter and the granted-then-cancelled permit rule in CPython's asyncio.Semaphore.acquire. Grant a worker directly to the selected future before returning it to the free count. Keep all operations on one event loop. Count queue occupancy in one place, including during timeout and cancellation. No additional dependency.

## Checks

Exercise burst limits, multiple workers, cancellation before and after a permit grant, queue expiration, memory pressure and upload failure. Verify untrusted metadata cannot alter priority. Compare full mixed bursts with and without the flag, validating every reply and recording both lanes' latency through p99.99 alongside overall throughput and Darwin memory. Measure the scheduling effect separately from real guest execution. The operator remains responsible for trusted classification and upstream load shedding. This cannot promise a deadline when a job is already running.
