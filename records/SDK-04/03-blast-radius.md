# SDK-04 · Configured world creation in Rust and Python

Both SDKs create an environment directly or from a reusable builder. Derived limits do not affect the template. All 1,290 environments remained at their configured page ceiling.

| Area | Finding | Verification |
| --- | --- | --- |
| Memory and mmu safety | Python clones share immutable input bytes. The builder delegates guest allocation to the same metered runtime. | Object creation, growth limits and an invalid page count were tested. Median final physical footprint and RSS were 16,089,688 and 48,070,656 bytes, then 15,483,456 and 47,431,680 bytes. |
| Determinism and branch isolation | Rust setters consume a configuration. Python methods return a derived configuration. Neither changes an already compiled program. | A pair of sibling configurations enforced distinct growth limits. Repeated creations began with the same private global and memory. |
| Security and escape surface | The same compile path handles all module shapes, imports and limit validation. | Tests rejected a host import, malformed input, exhausted fuel, zero fuel and zero pages. |
| Cross platform parity | No new platform calls. | The macOS arm64 wheel passed 13 tests on each of CPython 3.11, 3.12 and 3.14. Linux x86-64 and arm64 were not run. |
| Compiler tier compatibility | Existing Wasmer compiler and memory configuration remain authoritative. | Binary Wasm and WAT both instantiated. A compiled program could create multiple independent worlds. |
| Api and abi stability | The direct Program constructor remains supported. Added one-shot and fluent creation in both languages. | The Rust and Python examples ran against the tested implementations. |
| Hot path latency impact | The experiment compares repeated compilation and creation to compiling a builder once, then calling its program. It measures the additional compile work in the first mode. | Reusable setup took 4.8 ms median for this small module. Warm p50 / p95 / p99 were 2,540,750 / 4,384,667 / 7,786,500 ns, then 12,500 / 18,916 / 39,416 ns. Throughput was 337.84 and 67,020.38 verified operations per second. |
| Clean revertability | One focused branch with an isolated base. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The complete branch diff was reversed in a spare Git index and matched the base tree. |

## Test coverage

- 13 tests passed against the installed CPython 3.12 wheel.
- 13 Python tests passed on the minimum version, CPython 3.11.
- 13 Python tests passed against the same wheel on CPython 3.14.
- The Python guide ran against the installed package.
- All 10 Rust integration tests passed.
- The Rust guide passed as executable documentation.
- Both crates checked successfully.
- Both crates passed lint with warnings denied.
- Strict Rust documentation build passed.
- The direct and reused paths matched the independent hash. No environment exceeded its limit.

The builder configures instruction fuel and linear memory for plain Wasm. Filesystem, network and wall-clock policies are separate work.
