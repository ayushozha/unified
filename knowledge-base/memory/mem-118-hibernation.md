# AGT-21 · Hibernate idle worlds to a file and wake them by mapping it

An idle world can be written to a `.whib` file and dropped, so it holds no process memory. Waking maps the file privately: pages load on first touch, writes stay private, and the first request after wake took 0.86 ms (page cache) or 5.98 ms (SSD) at p50 for a real CPython 3.13 + SQLite world. Full state matched for 16 worlds and after `SIGKILL` plus a fresh process.

Rules learned:

- APFS fills skipped gaps under 16 MiB with real zero blocks; punch holes (EC-113).
- Use `F_RDADVISE` / `POSIX_FADV_WILLNEED` to warm a cold image. `MADV_WILLNEED` on macOS makes the whole mapping resident (EC-114).
- The default wake does not hash memory; `WakeVerification::Full` does (about 19 ms for 32 MB).
- Delta images (second pass): store only the host pages that differ from a shared base image and map them over it. 11.95 MB per world instead of 16.94 MB, same wake speed when the base is warm. Open the base once (`HibernationBaseImage`); reopening it per wake cost 0.6 ms (EC-114a).
- Compression and mapping do not mix: a compressed page must be decompressed into anonymous memory before the guest reads it, so delta images stay uncompressed and remain larger than WCHK (6.72 MB).
- `File::sync_all` on macOS is already `F_FULLFSYNC`. A durable image survives power loss; the flush is a fixed ~15 ms, so fewer bytes do not make it cheaper.
- Linux: tests and CPython parity pass in ARM64 and x86-64 guests (`benchmarks/wlk/agt21_linux.py`). Linux PSS/RSS count clean file pages a request maps, macOS footprint does not.
- Comparisons that are not equivalent: SIGCONT keeps all memory; pickle loses the open transaction. A new worker process needs 0.16 to 1.15 s before it can wake anything (owned by ENG-05a / INT-02a branches).

[Measured results](../../records/AGT-21/02-experiment-and-benchmark.json).
