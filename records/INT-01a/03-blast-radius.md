# INT-01a · Execute official SandboxFusion Python jobs offline

PythonRunner.run accepts official SandboxFusion requests and returns the corresponding response object. Use a private workspace and the pinned guest package for each request. Accept bounded stdin, file transfer and deadlines.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Lifetime | Context management closes each command world. The SDK creates a private package cache. The host retains memory after jobs. These figures do not establish a leak bound. Compression and peak usage are unmeasured. Final physical footprint and RSS were 663,520,720 and 945,356,800 bytes, then 794,510,992 and 1,076,543,488 bytes. |
| Determinism and branch isolation | Isolation | The file round trip returned all byte values, and the next request did not see its predecessor's file. The timeout test also verified a fresh next workspace. |
| Security and escape surface | Permissions | An operator digest pins the Python package. No network or host mounts. Transfer scripts run in the guest and validate paths and byte limits. This does not limit total memory across a process tree. |
| Cross platform parity | Platforms | Release wheel on macOS arm64 and CPython 3.12, with the WASIX 3.13.5 fixture. No other platform check. |
| Compiler tier compatibility | Compiler | Used the existing WASIX command SDK and its release compiler settings. No compiler changes. |
| Api and abi stability | Contract | The fusion extra uses sandbox-fusion 0.3.7. Python, canonical relative file names and the documented limits are supported. No other language or Jupyter parity. |
| Hot path latency impact | Timing | First job took 1.66 seconds directly and 1.92 seconds through the typed handler. The later four jobs include complete sandbox startup and teardown and show a regression. More measurements are needed for a reliable tail estimate. Warm p50 / p95 / p99 were 1,718,923,292 / 1,752,766,334 / 1,752,766,334 ns, then 2,613,097,250 / 3,101,286,500 / 3,101,286,500 ns. Throughput was 0.58 and 0.37 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- All 28 tests passed against the installed optimized wheel, including timeouts, host environment isolation, output and binary transfers.
- The optional dependency is packaged in the rebuilt wheel.
- Python lint passed.
- All four changed Python files are formatted.
- The documented request returned 42.
- All ten fresh jobs matched the arithmetic reference.

This sub-feature handles typed Python jobs only. HTTP and the official sync/async client calls require the next step. The smoke result includes two sequential groups in one process. The setup field measures request construction and verification overhead outside the jobs.
