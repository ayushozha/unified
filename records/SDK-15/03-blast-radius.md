# SDK-15 · Resource settings and interruption

A single immutable Python WorldConfig applies supported settings for either numeric Wasm or WASIX commands. Numeric calls use native fuel, page caps and optional per-call deadlines. WASIX commands use a deadline, retained output limits and a permission manifest. Invalid combinations are errors.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Each executor that uses a deadline creates one sleeping timer thread and joins it on teardown. Normal worlds allocate none. | Verified repeated cancellation, recovery and worker changes. Resident and physical memory include process caches. Compression was not measured. Median final physical footprint and RSS were 19,513,992 and 60,522,496 bytes, then 19,546,760 and 60,555,264 bytes. |
| Determinism and branch isolation | A timed-out call cannot commit guest changes or recover the fuel reserved for it. Wall time depends on host load. | Verified three failed calls on a reused store, 1,000 consecutive normal calls, four simultaneous timed branches and identical charges across rewinds. |
| Security and escape surface | Native fuel is deterministic. The watchdog is a wall-clock backstop. Compilation still requires trusted input. | Checked infinite loops after writes, unsupported resource combinations, a real timed process, input grants and truncated output. Each timer is disarmed under the same lock used to interrupt. |
| Cross platform parity | Wall deadlines on numeric modules require native Unix interruption. Unsupported hosts reject the configuration. | Verified on macOS arm64, host Python 3.11, 3.12 and 3.14. Linux and Windows were not tested. |
| Compiler tier compatibility | Use the engine's native Cranelift metering and optional interrupt polls. No guest globals are inserted. | A read-only guest call leaves its snapshot unchanged. A real guest write changes exactly one private global. Alternate compilers were not exercised. |
| Api and abi stability | The existing Limits struct remains compatible. The old checkpoint layout is incompatible with native fuel. | Changed program identity and included the timeout. A different deadline rejects restore. No C or WASIX ABI changes. |
| Hot path latency impact | Time the same calls with and without a one-second deadline. Only arms use a timer thread. | Six sequential pairs alternate order to reduce bias from background load. The first call and setup are separate. Results reflect a development wheel. Warm p50 / p95 / p99 were 18,125 / 31,667 / 118,917 ns, then 17,708 / 24,584 / 75,375 ns. Throughput was 43,452.37 and 49,025.65 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 48 tests passed against the installed CPython 3.12 wheel.
- 48 Python tests passed on the minimum version, CPython 3.11.
- 48 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 28 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- All 49,164 guest results matched the expected even integers. All twelve trials consumed identical fuel and call counts.

Numeric page caps cover linear memory. The WASIX runner cannot impose an aggregate fuel or memory quota on a process tree. WorldConfig rejects those requests. Queueing, compilation and checkpoint creation are outside the numeric deadline. Older middleware checkpoints require the original runtime. The manual Rust performance harness remains ignored in the ordinary test suite.
