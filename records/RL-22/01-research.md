# RL-22 · Turn-local returns for sampled tool programs

## Existing work

On private main 81d8d91 `benchmarks/omniworld/engine/src/rl.rs::CounterfactualNode` stores a fixed action-value vector for the numerical actor. The local `incident_grpo.py::trajectory_choices` already excludes a shared prefix but credits the entire continuation. A tool call can span several real language choices. Neither the existing learner, the private issue and PR check nor the RL chapter provides a way to estimate the first command's value while excluding the later continuation tokens from the gradient.

## Method

Use the common branch point from `incident_rollout.py::branch` and sample eight continuations. As in the existing counterfactual node, estimate one return per action. Here an action is the full command, defined by its selected tokens in the same legal language. Average the terminal grades of continuations that chose identical first commands. Broadcast the mean back to the corresponding samples so frequency still reflects the policy. Apply group normalization and the existing per-token objective just to choices in the branch command. Zero dispersion across action values yields zero relative credit and must stay visible. Neither the trunk nor the later Monte Carlo continuation gets a policy gradient for this node. Confirm that all prefixes, prompts and public branch observations agree before pooling samples.

Test repeated commands with different futures, mismatched roots and multi-token edits. Compare two update rules using the same real on-policy groups with frozen initial weights before drawing conclusions about their cost. Record separate learner and worker memory, action counts and terminal parity. A different weighting objective can change the learned adapter and is not evidence of a better policy by itself.
