# RL-12i · Generate tool commands with the real Qwen weights

## Existing behavior and reference

On private main 81d8d91 the numerical runner in `benchmarks/omniworld/engine/src/rl.rs` uses a small actor and critic. The local SDK example `vendor/wasmer-next/lib/sdk/rl-python/examples/trl_update.py::rollout` samples one digit from two Qwen logits with Hugging Face PEFT and TRL. It scores only the final choice. The new incident worker accepts real commands over a pipe. Neither the local code, private PRs nor matching issue searches supplied a multi-turn language policy for this worker. The RL chapter requires frozen reference weights and separation of learning from runtime throughput.

## Design

Use the same locally pinned Qwen2.5-0.5B-Instruct weights, model file digest, CPU and rank-eight PEFT projections as the existing example. Follow Transformers' Qwen2ForCausalLM.forward, which projects decoder hidden states through lm_head. For a constrained grammar it suffices to project the legal token rows on each actual decision. Verify that result against full logits. Build a token trie from public SQL, Python operations and syntactically valid service revisions. Sample an entire command autoregressively. Forced tokens have probability one. Store every nontrivial conditional log probability and its legal alternatives. No private grader output, hidden service selection or future observation enters a policy input.

Check the exact token strings, valid branching and causal conditioning. Compare separate and batched decisions at identical inputs with the real local model, including an independent full-vocabulary check. Track physical footprint, RSS and wall time. This sub-feature provides generation and scoring primitives for training. A legal grammar narrows the task. Report it explicitly. This is neither open-ended code generation nor a claim of a learned improvement.
