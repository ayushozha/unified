# PAR-09a · Reject excess requests before upload

## Existing work

The private repository's main revision 81d8d91 has no SandboxFusion service. The local implementation in `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/fusion_server.py::create_app` limits active executions with a threading semaphore inside `execute`. By that point `run_code` has read up to 3 MiB per request and asked the thread pool for a worker. `_metrics.py::WorkerMetrics` reports resident memory and occupancy but cannot refuse a request. The separate Rust SDK in `lib/sdk/world/src/batch.rs` dispatches in-process worlds. This HTTP limit cannot control that pool.

I checked the capability audit, domain notes and SDK tests, searched the private repository's PRs and checked Linear for matching work. No matching implementation was found. Existing clients expect an HTTP 503 when busy. The existing worker accepts only local requests.

## Decision

Use an [asyncio semaphore](https://docs.python.org/3/library/asyncio-sync.html#asyncio.Semaphore) on the worker event loop before receiving a body. Limit waiting callers and their time. Keep zero waiting slots as the default. Hold the slot through cleanup if a client cancels while [a shielded task](https://docs.python.org/3/library/asyncio-task.html#shielding-from-cancellation) is executing. A server-wide connection cap alone would also block a scrape during an incident.

Check [process RSS and available memory](https://psutil.readthedocs.io/en/latest/) before admission and again after a wait or upload. Honor optional byte thresholds. A failed sample under an enabled limit must decline the job. RSS may drop under compression, so the optional system reserve gives a second signal. Neither measure is a hard allocation limit.

## Expected effects and checks

This affects the optional local HTTP worker, its CLI and private metrics. Leave guest code, native SDK, other routes, ABI and the default dependency set alone. Test the first and last slot, timeouts, interrupted client, bad body, runner exception, pressure changes, metrics accounting and recovery. Exercise an actual listener and verified WASIX results. Compare sequential busy responses before and after with body byte counts and both Darwin memory measurements. Keep the latency of rejection distinct from the latency of a Python job.
