# INT-06a · Prime Verifiers tool state

Host-approved Prime tools receive their own Wasmer world on each rollout. The real rollout loop, message parser, scorer and cleanup handler were exercised with scripted client responses.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Rollout memory | A cleanup hook drops the state reference even if cancellation interrupts the client. Memory includes the dataset and both dispatch paths. Final physical footprint and RSS were 233,456,720 and 305,577,984 bytes, then 233,489,488 and 305,610,752 bytes. |
| Determinism and branch isolation | Isolation | Two concurrent rollouts scored 1.0 and 0.0 on their own histories. The template was unchanged. |
| Security and escape surface | Tool authority | The world argument is omitted from the schema and rebound by the host even if supplied in a message. Tool implementations are trusted. |
| Cross platform parity | Platform | Tested on macOS arm64 only. Linux x86_64 and arm64 were not run. |
| Compiler tier compatibility | Compiler | Used the release extension from AGT-25a with new Python source. No compiler changes. |
| Api and abi stability | API | The optional Verifiers 0.3.1 classic interface leaves the C and WASIX APIs unchanged. |
| Hot path latency impact | Dispatch cost | Typed message dispatch added 3.334 microseconds at the median. Warm p50 / p95 / p99 were 6,875 / 8,833 / 14,416 ns, then 10,209 / 12,084 / 16,708 ns. Throughput was 137351 and 95063.02 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 4 tests passed with the changed Python package and optimized native module.
- tool returned 6 and template stayed at 5.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- All 1,799 tool replies matched per path over seven isolated sessions. The template stayed unchanged.

Scripted offline client messages exercise the classic StatefulToolEnv interface. The persistent Python environment remains separate.
