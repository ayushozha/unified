# RL-12k · Reproducible training and unseen evaluation

## Starting point

Private main 81d8d91 has the numeric actor in `benchmarks/omniworld/engine/src/rl.rs`. The local `benchmarks/wlk/group_training.py::child` checks four updates and discards the learner. `chronolab_scenarios.scenario` defines 240 train and 200 separate evaluation cases. The checked private PRs and local RL chapter do not have an end-to-end CPU run using the new incident trainer with loss, reward, elapsed time and all tool work recorded.

## Experiment design

Use the v2 design's group size of eight, 120 updates per mode and the established AdamW, KL and cosine settings. Compare flat episodes with two matched branch modes, one restoring a live prefix and one replaying it. Keep the branch credit estimator, weights, case order, generation settings and per-attempt seeds identical across the latter pair. Report any recovery trial separately with both its failed and replacement group counted. Hold out the evaluation split from training. Evaluate the initial and final adapters on every evaluation case with greedy decoding and complete private grading. Use an additional sampled protocol only if explicitly labelled.

Write compact per-step JSON records to the requested private output directory. Include model and adapter digests, versions, actual tool calls, elapsed time, cold and warm statistics and both processes' footprint and RSS. Preserve a local copy of each final adapter using PEFT safe serialization. Verify saved weights and frozen base. No private labels enter the prompts or model save. Summarize both reward over elapsed seconds and reward over commands, paired holdout rates and uncertainty. Cost estimates in design documents are not measurements. These are controlled internal experiments on the same backend and do not establish a speed ranking against another product.
