# RL-12c · Connect agent actions to live order, telemetry and model state

## Research

`benchmarks/omniworld/omniworld_core.py::_refresh_obs` on private main 81d8d91 has 16 inputs, and its `step` wraps arbitrary integers into eight actions. The existing SDK `WorldEnv.step` uses the [Gymnasium transition contract](https://gymnasium.farama.org/api/env/). The newer ChronoLab design requires 32 real observations and 12 actions. I searched the benchmark and SDK sources, private PRs, Linear and the RL domain chapter. The local `chronolab.py::RiskStream.advance` updates a real model, while `chronolab_ledger.py::SettlementBook` posts sales and costs. Neither can yet run an episode.

## Design

Use the existing stream and the same open SQLite transaction. Expose bounded numerical inputs derived from actual balances, open incidents, stock, telemetry quantiles, forecast and classifier state. Apply validated integer actions for reconciliation, settlement, collection policy, retraining, payment terms and inventory. Model decisions determine accepted orders and delayed chargebacks. Loss of equity terminates an episode, while reaching the step horizon truncates it. Never silently step a finished episode. Use the existing [incremental estimator](https://scikit-learn.org/stable/modules/generated/sklearn.linear_model.SGDClassifier.html) on the current frame. A separate verifier must own any holdout labels and grading rules.

## Boundaries and checks

Keep the guest modules available in the private ChronoLab mount. Preserve the original 16-input benchmark. Exercise all actions, invalid inputs, termination, reproducible trajectories, inventory and balance invariants and a regime change. Check fresh and restored futures inside a stock WASIX guest. Record numerical transition time separately from guest startup or inference. No learned policy or training gain is implied by this step.
