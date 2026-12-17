# RL-21 · Recover an uninformative language group from an earlier state

## Existing behavior

The numerical actor in private main 81d8d91 at `benchmarks/omniworld/engine/src/rl.rs` scores a fixed action vector. In the local Qwen trainer `incident_grpo.py::advantages` returns zero for a constant reward. `incident_rollout.py::branch` preserves a single trunk and the local `engine/src/incident.rs::Worker` exposes nine slots used by the active root and eight continuations. Neither the checked implementation and RL chapter nor the private PR search provides an earlier healthy state for this learner. The v2 design asks for a bounded rolling history, a localized retry and a count of every sampled command.

## Design and cost

Keep at most two earlier guest snapshots alongside the original nine slots. Save the trunk's state before each call and expire older entries in arrival order. When the eight terminal grades are identical and below full reward, try exactly one new group from the nearest retained error-free state. Do not select the best score. Use fresh lane streams for the recovery attempt and keep both groups' counts and rewards. Skip branches that have no eligible ancestor. Never resample a complete success or report a worker failure as a poor grade. Close all temporary handles at the end. Bounded active memory increases by up to two saved states. The default path should not retain additional states.

Test all-zero, constant partial, perfect and varied rewards, retry accounting, exhausted history, and worker failure. Measure both the extra work and decisions recovered for a reproducible failed rollout using a genuine guest and private grader. Distinguish intentionally forced failures from production frequency. Include terminal equality and state checks, physical footprint and RSS in the worker and CPU trainer. This implements training infrastructure without a competitor run.
