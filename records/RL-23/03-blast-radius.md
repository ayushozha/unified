# RL-23 · Recorded host tools in offline Python

Add a synchronous exchange between a WASIX Python command and host functions explicitly granted for that invocation. The recorder captures request digests and replies. Replay checks their order and cannot take any live tools.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Read each length before allocating. Cap messages at 64 KiB and each command at 64 calls. | Checked the 64 KiB boundary, smaller command limits, a short invalid header and oversized host replies. The measurements cover the host process after each command. Final physical footprint and RSS were 472,319,152 and 681,754,624 bytes, then 473,367,728 and 682,803,200 bytes. |
| Determinism and branch isolation | Each command owns a recorder or an independent replay cursor. | Checked duplicate replay, altered names or bytes, an unused tail and recovery after a failed guest. No guest clock or filesystem replay is implied. |
| Security and escape surface | Each supplied host function is accessible to the entire guest. The application must validate arguments and bound its work. | Verified Python and input grants, missing names, redacted host failures, invalid handlers and forbidden live providers on replay. The tape is private and unauthenticated. |
| Cross platform parity | The new layer uses PyO3 and existing Tokio process pipes. | Exercised on macOS arm64 with the pinned Python 3.13.5 WebC. Linux remains unmeasured. |
| Compiler tier compatibility | No compiler or lowering changes. | Built with nightly Rust and used the optimized SDK. Other compiler tiers remain unmeasured. |
| Api and abi stability | Add a method to the Python command object. Keep existing command and recorder interfaces. | All 91 previous SDK tests passed. A tool was also able to call a different sandbox. |
| Hot path latency impact | Time request to reply inside the guest. Exclude the interpreter startup from warm call timing. | The live path included a real Python callback. Replay supplied its stored bytes. Live latency had a long tail and should be remeasured on the deployment host. Warm p50 / p95 / p99 were 29,416 / 927,542 / 3,157,500 ns, then 24,625 / 100,708 / 157,000 ns. Throughput was 4814.02 and 23442.57 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 16 live guest tests passed, including deadline recovery and a smaller replay budget.
- 91 existing SDK tests passed with the new optimized wheel.
- Clippy passed with warnings denied on the Python binding.
- The optimized Python wheel built successfully.
- The example returned the same result twice with a single invocation.
- Ruff passed on the changed Python files.
- Formatting passed on the changed Python files.
- Across five guest commands, 320 live SHA-256 calls and 320 replayed results matched the independent digest. All recordings were byte-identical and replay made zero provider calls.

Host callbacks must enforce their own deadlines. A timed-out guest cannot undo earlier side effects. Never retry automatically. No model service or credential was needed. The separate INT-02 integration covers the Monty Python-facing interface. Three pre-existing warnings in wlk-vnet-host remain.
