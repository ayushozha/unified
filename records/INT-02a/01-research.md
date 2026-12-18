# INT-02a · Measure and accelerate isolated Python feeds

## Baseline and gap

The private origin/main at 81d8d91 has no Python feed adapter. There is no production or integration branch. The local experiment starts from 56c0e45, which includes INT-02. GitHub PRs 1–10 cover the engine and file state. There is no open PR for this path. The Linear searches for Unified with Monty and latency returned unrelated issues.

- In vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/monty.py lines 66–178, Monty reads and hashes the WebC on construction. checkout starts a thread and a WASIX interpreter. Each request and lookup crosses queues and a bounded RPC channel. _monty_guest.py lines 49–87 parse, compile, capture output and encode JSON every time.
- In the same SDK, src/commands/rpc.rs lines 10–146 limit calls, verify grants, enforce deadlines and record replies. Session isolation, exact call count, revocation and refusal to replay an effect must survive optimization. The old session allows 63 exchanges after startup. This prevents the upstream thousand-call test from completing.
- In lib/sdk/world/src/lib.rs lines 141–218 and 366–448, Program::with_config and World::call already provide an import-free, fuel-metered Wasm sandbox. lib/sdk/rl-python/src/lib.rs lines 98–136 and 241–273 expose Program and typed calls. Check the special cost of a mutable world with an exported memory even for stateless numeric programs.
- [Monty v1.7.0](https://github.com/pydantic/monty/tree/46a2daa8a6273216bd3969d23576bfcfa998b460/crates/monty-bench/benches) separates parse-once execution, cold and warm checkout, 1000 callbacks, and 20 replies with 100 records each. Its [Python script](https://github.com/pydantic/monty/blob/46a2daa8a6273216bd3969d23576bfcfa998b460/scripts/startup_performance.py) waits one second before each checkout. Keep those timing boundaries. Separate the Python and Rust drivers and label any difference.
- [Wasmer Engine](https://github.com/wasmerio/wasmer-runtime/tree/19af563a69eea5bd4828c4495022385557bfe59f/benches) at alpha 4 has dedicated Criterion cases. No alpha 5 release, tag, registry package or local binary was identified on December 17. Leave that comparison pending. CLI and engine versions are separate.

## Hypothesis and design

Measure time spent opening the interpreter, crossing a feed, compiling and running arithmetic, crossing a tool boundary and creating a plain numeric world. Reproduce the four earlier same-source cases including changing inputs and the official workloads. Report failures and unsupported cases separately.

Try a bounded compiled execution tier. Lower a strictly checked subset of Python to fuel-metered WebAssembly and keep compiled code reusable across checkouts. Only immutable code may be shared. Bind mutable inputs, local state and current tool grants to the specific feed. Use the existing WASIX sandbox for unsupported syntax before any external effect. Fail closed when a call might already have run. No executing guest Python on the host, caching answers, pre-evaluating benchmark inputs, speculative callbacks or silently discarding changed globals. Keep the existing constructor behavior and WebC checks available. Measure whether the typed path can avoid mutable-memory costs.

An ordinary guest bytecode cache would still pay for WASIX startup and bytecode execution on each loop iteration. Reusing a dirty interpreter across tenants is unsafe. Running user text through host eval or exec violates isolation. First test bounded code generation, isolation, limit enforcement, errors, state migration, cold and warm latency, throughput and physical memory. Record any unsupported behavior explicitly. Keep changes to the compiler and executor independently reversible from the benchmark harness and any later engine optimizations.

## Scope of checks

Run one timed suite at a time on the same Mac. Verify outputs, callback arguments and ordering, deadlines, large integers and negative remainder, invalid code, escaped names, tool revocation and no duplicate effects. Measure RSS and Darwin physical footprint with live sessions. Report setup, p50, p95, p99 and raw trial counts. Preserve the full source, input and executable identities. Run the SDK tests and lints before credit, compare against genuine native execution separately, and keep feature work paused until the requested comparison is settled.
