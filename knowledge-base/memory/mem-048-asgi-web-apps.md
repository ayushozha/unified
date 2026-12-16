# LNG-09 · FastAPI and Starlette inside a WASIX interpreter

HTTPX can call both frameworks directly inside the WASIX interpreter. Reuse the pinned Pydantic bundle and verify the complete manifest chain. For this endpoint the warm median was 551 μs with Starlette and 676 μs with FastAPI. The FastAPI path performed schema binding during routing and took about 23% longer. Both used HTTPX for every request. The 20 μs shared-memory target is unverified and is measured separately.

[Measured results](../../records/LNG-09/02-experiment-and-benchmark.json). All 130 ASGI results matched independent status and arithmetic checks. Both sets had the same digest.
