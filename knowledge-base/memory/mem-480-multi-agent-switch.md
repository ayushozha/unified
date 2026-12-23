# RL-16 · Multi-agent environments on the virtual switch

`vendor/wasmer-next/lib/sdk/multi-agent` (`wasmer-multi-agent`) runs each agent and a referee as Python guests in separate sandboxes, each with its own `Net` on one `Switch` (`Switch::network_with_policy`, `Network::namespace`). The host drives them with JSON lines over stdio, so no world needs a route to the host. `Grant { from, to, port, transport }` is the only way to reach a peer.

A step is act (all at once), send (one agent at a time), resolve (the referee alone sets rewards). With a seed the sending order comes from SHA-256 of seed, step and name, and the admission hook refuses datagrams outside a turn. That works because vnet asks the policy for every UDP send and an in-process send is complete when it returns. TCP writes are not gated (EC-481). Without a seed all agents send at once: at 64 agents that was 808 steps/s against 240 seeded.

Python: `wasmer_rl.multi_agent.ParallelWorlds` and `CycleWorlds`, after PettingZoo's parallel and AEC APIs. PettingZoo itself was not installed, so conformance was not run.

Guest tests are `#[ignore]`: set `WASMER_TEST_FILES` and run `cargo test --release -p wasmer-multi-agent -- --include-ignored`. Build the Python module with maturin; a plain `cargo build` links the wrong Python and crashes on import.

[Measured results](../../records/RL-16/02-experiment-and-benchmark.json). Edge cases EC-480 to EC-489.
