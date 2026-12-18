# INT-02a · Compile a bounded integer feed without opening CPython

Opt in to checked integer execution, sharing code across fresh checkouts. Unsupported requests can enter WASIX before any effect.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Memory | A bounded code cache and numeric locals replace eager CPython checkout. The process running the adapter used 20,857,456 bytes physical and 43,827,200 bytes RSS. Separate Monty worker memory is excluded. |
| Determinism and branch isolation | Isolation | A new Wasm world runs each pure prefix. Binder state, request inputs, deadline and grants belong to one checkout. Verify state transfer, rebinding, cancellation and denial of reentry. |
| Security and escape surface | Security | Reject oversized source and unknown syntax before code generation. Use generated local names, fixed fuel and checked arithmetic. Never reissue a callback or execute guest Python on the host. |
| Cross platform parity | Platform | Tested the ARM64 macOS release wheel, CPython 3.12 and the pinned local Python WebC. No new cross-platform claim. |
| Compiler tier compatibility | Compiler | Lower signed arithmetic and Python remainder rules to import-free Wasm. Trap before returning a wrapped integer. Defer unsupported cases to the existing CPython guest. |
| Api and abi stability | Compatibility | The compiled class is opt-in. Preserve the original constructor and checkout. Only JSON values migrate. The numeric transcript cannot be used as a WASIX binary tape. |
| Hot path latency impact | Latency | These warm feeds include the Python driver. Compiling the first call costs more than Monty in three cases. The test uses 42 warm samples per runtime per case. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- The isolated SDK copy completed the full local suite. 172 passed, 11 skipped.
- Ruff passed.
- Formatting passed.
- Result equality, latency, throughput and host process memory were recorded in the experiment.
- Built a clean wheel and staged its native extension for the suite.

Only synchronous integer workloads in this experiment. The upstream Rust interpreter suite, richer Python and the Wasmer alpha 5 comparison remain open.
