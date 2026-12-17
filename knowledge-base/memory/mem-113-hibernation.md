# AGT-21 · Hibernate idle worlds to a file and wake them by mapping it

An idle world can be written to a `.whib` file and dropped, so it holds no process memory. Waking maps the file privately: pages load on first touch, writes stay private, and the first request after wake took 0.86 ms (page cache) or 5.98 ms (SSD) at p50 for a real CPython 3.13 + SQLite world. Full state matched for 16 worlds and after `SIGKILL` plus a fresh process.

Rules learned:

- APFS fills skipped gaps under 16 MiB with real zero blocks; punch holes (EC-113).
- Use `F_RDADVISE` / `POSIX_FADV_WILLNEED` to warm a cold image. `MADV_WILLNEED` on macOS makes the whole mapping resident (EC-114).
- The default wake does not hash memory; `WakeVerification::Full` does (about 19 ms for 32 MB).
- Still losing to native pickle on disk bytes (16.9 MB vs 1.7 MB) and median hibernate time (33.8 vs 22.8 ms). A new worker process needs about 300 ms (mostly `.wasmu` and stdlib VFS load) before it can wake anything.

[Measured results](../../records/AGT-21/02-experiment-and-benchmark.json).
