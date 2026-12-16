# INT-01 · SandboxFusion Python requests on a local HTTP listener

Serve POST /run_code with upstream Python request and response types over a loopback Starlette application. Bound upload size, read duration and concurrent WASIX jobs. Reject malformed data without returning program text.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Footprint | One active job by default. The upload ceiling is three MiB and the runner enforces separate command and file bounds. The host retains code and caches. There is no process-tree memory limit. Compression and peak usage are unmeasured. Final physical footprint and RSS were 684,688,800 and 973,045,760 bytes, then 799,442,552 and 1,088,012,288 bytes. |
| Determinism and branch isolation | Isolation | A timed out job left no marker in the next request. Each job uses a fresh sandbox. The admission slot was reusable after completion. |
| Security and escape surface | Access | Bind the CLI to IPv4 loopback. Reject nonlocal host headers, browser-origin requests and client-supplied runtime settings. No authentication, remote serving or arbitrary host execution is provided. Use controlled local workloads only. |
| Cross platform parity | Platform | Tested macOS arm64, CPython 3.12, sandbox-fusion 0.3.7, Starlette 1.10 and Uvicorn 0.58. The Python source used the identical release native module from INT-01a. |
| Compiler tier compatibility | Compiler | No native source changed. The Python process loads the release module and the pinned guest WebC. |
| Api and abi stability | Contract | Official sync and async clients parsed actual Python responses including exceptions and timeout. This scope is Python code verification, with relative files. Other languages and APIs are unsupported. Optional dependencies leave the base import unchanged. |
| Hot path latency impact | Timing | The client and HTTP listener added about 232 milliseconds to the median of four subsequent full jobs in this comparison. Each job creates a new sandbox. A larger sample is required to estimate the tail. Warm p50 / p95 / p99 were 1,469,408,292 / 1,599,641,042 / 1,599,641,042 ns, then 1,701,774,291 / 2,394,993,541 / 2,394,993,541 ns. Throughput was 0.67 and 0.53 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- All 15 integration and request tests passed with the release native module.
- Lint passed on all changed Python files.
- Formatting passed.
- The documented client returned 81. The CLI stopped and the port closed.
- All ten jobs matched the independent reference.

This integration covers Python POST /run_code with the documented limits. It does not emulate every SandboxFusion language, Jupyter or grading APIs. The busy-worker check used a controlled blocking handler. The real sync and async calls used WASIX.
