# RL-12j · Train on an eight-lane group of real incidents

## Baseline and references

Private main 81d8d91 contains the small numerical actor in `benchmarks/omniworld/engine/src/rl.rs`. The local `vendor/wasmer-next/lib/sdk/rl-python/examples/trl_update.py::rollout` exercises the official Hugging Face TRL GRPO trainer on one final digit. `benchmarks/omniworld/qwen_policy.py::Policy.sample` now records every conditional command probability, and `chronolab_worker.py::IncidentWorker` can keep eight independent states. The checked private PRs and local RL chapter do not identify a multi-turn optimizer on this interface.

Follow TRL 1.18 GRPOTrainer's per-token importance ratio, clipped surrogate and equal per-completion weight. Use the exact KL on each finite legal vocabulary against the base with LoRA disabled. The CPU policy is deterministic for fixed model weights, request and generator. Take one AdamW step per group with the recorded behavior probabilities. Test clipping independently because on-policy samples should have ratio one at collection. Group reward is from terminal guest verification only. Constant returns carry no advantage and must be counted.

## Proposed change and expected effect

Use a shared public dialogue and exactly eight independent random streams. Run a bounded SQL inspection, then choose operating actions and service revisions. Provide the active public service text and command results to the model. Withhold private settings, intended repairs and grades. No fixed answer token. Only independent rollout suffixes receive credit. For the first control, replay starts each guest from a clean opening. Do not infer any advantage from a sampling trace alone. Verify complete teacher log probabilities, gradients and unchanged base weights, then compare serial and batched generation with the same episode seeds. Measure both the learning process and the worker at group boundaries. Restrict changes to the local training driver and its tests. Long-run convergence, holdout results and live tree credit are separate checks.
