# RT-04 · Verify requested placement on persistent execution workers

Expose optional CPU binding on Linux and quality-of-service selection on macOS. Apply each request once on the persistent Rayon worker and verify it before a pool accepts work.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Allocate placement data only during worker creation. Test invalid sizes, rejected initialization and shared admission limits. Measure live memory while all guest lanes remain allocated. Final physical footprint and RSS were 4,268,572 and 13,959,168 bytes, then 4,334,096 and 13,090,816 bytes. |
| Determinism and branch isolation | Isolation | Only configure the current worker. Verify effective settings across multiple calls and guest traps. Check that the creating thread keeps its original configuration and output order is stable. |
| Security and escape surface | Security | Validate requested CPUs against the allowed mask, reject duplicate or out-of-range IDs and do not change process-level scheduling policy. Keep the existing admission and memory checks. |
| Cross platform parity | Platform | Exercise actual CPU masks in x86-64 and ARM64 Linux guests. macOS has thread scheduling classes, with no guarantee of a particular core. Unsupported placement fails explicitly. |
| Compiler tier compatibility | Compiler | Worker setup uses existing platform bindings and Rayon. No change to module compilation, the guest import table or generated code. |
| Api and abi stability | Compatibility | Leave default pool constructors unchanged. The new constructor takes a request per native thread and an optional shared admission guard. |
| Hot path latency impact | Latency | Compare the same four-worker, 64-lane batches with inherited and user-initiated scheduling. Timed calls include ordered guest results, with output checks included in throughput. Warm p50 / p95 / p99 were 267,875 / 420,958 / 585,291 ns, then 260,042 / 513,916 / 1,305,375 ns. Throughput was 3537.48 and 3047 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- The enabled release unit, integration and documentation tests passed on macOS.
- The release library compiled.
- Strict Clippy passed.
- The checked Rust modules passed rustfmt.
- The focused tests passed under Linux x86-64 emulation.
- The Linux library tests passed.
- The focused tests passed in an ARM Linux guest.
- Ruff passed.
- Formatting passed.
- All four runs matched the independently computed ordering and digest over 5,001 batches of 64 lanes per process. Each explicit request had to pass worker-side verification.
- The Linux x86-64 executable was freshly built from this checkout.
- The Linux ARM64 executable was freshly built from this checkout.
- The release test executable was rebuilt from this checkout in a private target directory.

A Linux CPU mask can restrict where a thread executes. Exclusivity requires the host scheduler to reserve CPUs. macOS quality of service cannot guarantee latency or processor choice.
