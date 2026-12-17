# INF-02a · Run a single offline worker with Slurm

Package a static Linux executable with read-only WASIX inputs and run a single pipe client through srun, directly or with Apptainer. Let a worker select a fresh scratch directory for private native code. Assign a separate disk-backed work directory to the contained job after the default temporary mount filled during compilation.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | Record launch and live physical and resident memory, scratch bytes and final handle counts in four processes. Discard private files on normal exit. A killed process can leave its scratch directory behind. Final physical footprint and RSS were 943,867,560 and 1,088,045,056 bytes, then 1,201,440,928 and 1,128,652,800 bytes. |
| Determinism and branch isolation | Isolation | A private temporary directory has mode 0700. Keep the original read-only input tree separate. Sample two workers with independent caches and reject leftover files after clean shutdown. |
| Security and escape surface | Security | The bundle author and installer must be trusted. Verify matching target ELF files without dynamic dependencies. An unsigned transfer hash detects corruption but cannot identify a publisher. Strip inherited worker environment variables. |
| Cross platform parity | Platform | Build GNU Linux static workers for x86-64 and ARM64. Run both scheduler paths on Linux ARM64 and measure worker costs separately on macOS ARM64. |
| Compiler tier compatibility | Compiler | Apply crt-static only to the worker binary. Inspect the ELF program headers and dependencies after linking. Compile WASIX code into each job's own directory. |
| Api and abi stability | Compatibility | Preserve interactive JSON input and output and the existing cache path for users who omit the scratch setting. Require an absolute path for the optional image. |
| Hot path latency impact | Latency | Measure worker launch and each accepted command across two independent runs per mode. Exclude restore, private scoring and scheduler startup. Warm p50 / p95 / p99 were 23,814,750 / 45,631,541 / 46,110,292 ns, then 27,482,334 / 48,555,875 / 57,993,291 ns. Throughput was 33.86 and 32.3 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Built the optimized worker.
- The enabled optimized Rust tests passed. Ignored workload tests are separate.
- No new Clippy findings on added lines. Existing warnings remain.
- The Python integration checks passed with the rebuilt release worker.
- The checked Rust modules passed formatting.
- Ruff passed.
- Formatting passed.
- All four processes produced matching replies and private grades for 128 turns, with no retained snapshots. Both fresh caches were populated and removed. The Linux scheduler separately returned matching full grades for direct and container runs.
- Verified the target machine, static executable and every bundled file on aarch64.
- Verified the target machine, static executable and every bundled file on x86_64.
- Shell syntax passed.
- Both real Slurm tasks passed the four command check and returned matching full grades.
- Identical executable and input hashes before and after the launcher repair.
- The launcher returned the command's exit code, created a new private work directory per call, and removed it on success and failure.

Single-node local Linux scheduler. No hosted deployment or GPU allocation. The macOS comparison isolates compilation and command latency.
