# PAR-09a · Bound worker admission before reading uploads

The loopback worker now bounds waiting requests, declines excess work before reading the body and can check both process RSS and host free capacity. Active code retains its slot on cancellation.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | One slot covers the upload and synchronous execution. Queued requests do not read a body. Process size and system availability checks are optional and cannot cap in-flight allocations or network buffers. Final physical footprint and RSS were 52,314,736 and 67,485,696 bytes, then 52,511,344 and 67,682,304 bytes. |
| Determinism and branch isolation | Cancellation | An interrupted upload releases its slot. Cancelling the caller of a running job retains capacity until the thread returns. Calls keep separate guest workspaces. |
| Security and escape surface | Isolation | The worker keeps both loopback and origin restrictions. The response never reveals actual limits, memory values, inputs or exception data. A slow upload occupies a slot until its deadline. |
| Cross platform parity | Platform | The tests used macOS arm64. psutil supplies the optional checks. Compression can reduce RSS even as pressure rises. Linux operation was not measured. |
| Compiler tier compatibility | Compiler | The native compiler path is unchanged. Five successful jobs used the installed release engine. |
| Api and abi stability | Compatibility | New call arguments are optional. The same 503 response is returned earlier when busy. An overloaded worker may reject a body that would have failed validation. |
| Hot path latency impact | Rejection latency | Timing covers busy HTTP route dispatch with 1 MiB inputs, without client transport or job execution. Old and new run sequentially in one process. A sample is not an end-to-end service guarantee. Warm p50 / p95 / p99 were 110,334 / 286,208 / 640,750 ns, then 2,750 / 2,916 / 3,375 ns. Throughput was 6960.78 and 300129.06 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 20 passed, including invalid limits, queue saturation, timeout, cancellation, recovery, RSS, available memory and failure to read a sample.
- 47 existing worker tests passed.
- No new default dependency.
- All three options appear in command help.
- Ruff passed.
- Ruff verified all five files.
- Both response digests matched, no rejected bytes were read in the new route, and all five real jobs passed.

One local event loop. Active work is never preempted. The separate in-process native SDK pool requires an independent check. Transport buffers are outside this service limit.
