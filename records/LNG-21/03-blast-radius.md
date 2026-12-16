# LNG-21 · Measure real application calls from the OmniWorld host

Use the same two guest POST handlers on a verified wheel mount. Provide the virtual random_get and fd_write imports to WASIX extensions on load, fork and slot restoration. Test full host-to-router calls.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Guest memory | Supply fixed-size output slices and verify the returned prefix before decoding the status. The values below cover FastAPI. Flask is recorded separately. Compression and peak usage are unmeasured. Final physical footprint and RSS were 371,065,768 and 495,648,768 bytes, then 341,361,600 and 499,269,632 bytes. |
| Determinism and branch isolation | Forks and slot restore | Both applications returned 201 on a sibling, a rewound parent, and a new executor mounted from a saved slot. Virtual RNG and descriptor state belong to the active world. |
| Security and escape surface | WASI imports | Expose just random_get and fd_write from the existing per-world kernel to side modules in the Preview 1 namespace. Use a private directory prepared exclusively from checked wheels. Protect the directory from later edits. This benchmark assumes trusted fixtures. |
| Cross platform parity | Host | Ran macOS arm64, wasm32 CPython, Pydantic core and MarkupSafe. No Linux result. |
| Compiler tier compatibility | Compiler | Native release with Cranelift for the guest and side modules. Other compiler tiers are untested. |
| Api and abi stability | Contract | POST routes use the existing bounded handler contract with the two-byte status. No network listeners or exported SDK ABI changes. The direct host path is exercised by the test harness. |
| Hot path latency impact | Timing | Primary series is FastAPI. Flask text and direct medians were 227.75 and 141.83 microseconds. Two repeated comparisons saw direct FastAPI medians of 60.17 and 155.79 microseconds and Flask medians of 128.38 and 92.71 microseconds. Neither reached 20 microseconds. Run-to-run variance prevents a general speedup claim. Warm p50 / p95 / p99 were 86,625 / 97,542 / 195,042 ns, then 110,416 / 163,000 / 355,917 ns. Throughput was 11038.41 and 8575.52 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- Both application handlers passed empty, maximum size, 404 and recovery checks. Invalid frame lengths and statuses were rejected.
- A fork, rewind and a remount into a blank interpreter passed.
- Five checks covered fresh installation, traversal, invalid members and corrupt archives.
- Formatting passed for the new harness and fixture loader.
- All changed Python files passed lint.
- Verified all 1,028 replies and recorded both failed latency goals.
- Two further comparisons matched all replies. The 20 microsecond target remained unmet.

The pass verdict covers correctness. Both frameworks missed the 20 microsecond latency target in every run. The catalog remains partial. Clippy on the earlier engine reported the pre-existing GuestCtx mutable slice from a shared reference, tracked separately.
