# Cross-platform learner validation with live Python worlds

## Current implementation

The private main branch at 81d8d91 defines `train_wasmer8_cell` in `benchmarks/omniworld/engine/src/main.rs:994` and the policy update in `src/rl.rs:275`. The worker generates both ordinary trajectories and counterfactual actions. The complete benchmark starts sixteen threads and evaluates five seeds. Its default execution also runs the separate 32,768-world capacity experiment before training. There is no production or integration ref. The related private PRs are merged. Reviews on #8 and #9 concern checkpoint, relocation and filesystem details. The training worker is unchanged there. The Linear search returned no matching Unified learner ticket.

The local branch begins at b2341d4. It includes the working Linux process counters, the shared fixture loader, the episode scheduler and a repeated Linux save test. The scheduler already evaluates actual Python policies. The snapshot test checks state. Neither supplies an observation to a real policy update across macOS ARM64, Linux x86-64 and Linux ARM64. The generated crate index excludes the OmniWorld benchmark binary. I checked the current code and benchmark reports, the RL domain chapter, the register, handoff notes and hardware constraints directly.

## Scope

Extract the worker's existing collection loop from the closure at `main.rs:999` so a bounded test can call the same rollout, reward and rewind code as the full training run. Preserve the standard workload, seed arithmetic, stop conditions and update order. Do not introduce a smaller public benchmark or modify package dependencies. Follow the [official OpenAI PPO training order](https://spinningup.openai.com/en/latest/algorithms/ppo.html). Collect actions under the current weights, run the original update, and use the result to collect fresh data. Keep the fixture-heavy validation explicit with the [Rust test harness](https://doc.rust-lang.org/book/ch11-02-running-tests.html).

## Evidence and risk

Run real CPython and SQLite. Compare ordinary and branched rollouts under ordinary and shifted conditions. Verify ordered actions, finite targets, actual branch nodes, nonzero learning updates, reproducibility on repeat, holdout evaluation on fresh worlds and restoration of the source snapshot. Validate both CPU architectures and distinguish emulation from hardware virtualization. Raw durations cover collector and update cost, excluding fixture setup and holdout verification. The release suite, static checks, and a source comparison must protect the existing path. Failure to produce a sample, learn, restore or evaluate fails the check. This is a portability test. A brief run cannot establish training quality or the complete five-seed result.
