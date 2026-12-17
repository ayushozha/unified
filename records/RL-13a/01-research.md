# RL-13a · Fork the live incident inside an eight-way Qwen update

## Current implementation

Private main 81d8d91 has a numeric counterfactual actor in `benchmarks/omniworld/engine/src/rl.rs::CounterfactualNode`. The local `incident_rollout.py::rollout` starts eight trajectories at the same opening. `incident_grpo.py::Learner.update` trains on legal-token probabilities. No local code path, issue or existing private PR identified by the RL search runs the language-model optimizer on a shared intermediate command state. The OmniWorld v2 design specifies a replay control with the same command prefix and an active checkpoint treatment.

## Design and risk

Reuse the local `Worker::handle` save and restore operations and the tested per-lane generator streams. Sample the public prefix once. In replay mode execute it independently in each lane from turn zero and require identical observations before accepting a continuation. In shared mode restore the live guest at the branch point. Limit the prefix to legal nonterminal turns. Feed back only the public prefix, reward each suffix with its private grade, and exclude prefix likelihoods from the gradient. Follow the established group-relative clipped loss and frozen-base KL.

Compare command and grade digests, tool counts, training state, the time spent on a real group and both worker and learner memory. Do not treat equivalent trajectories as proof of improved convergence. A shared command cannot be assigned eight independent credits. No external runtime, credential, remote endpoint or competitor measurement is involved.
