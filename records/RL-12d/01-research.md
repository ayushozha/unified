# RL-12d · Separate procedural training and evaluation worlds

## Evidence and scope

The private main at 81d8d91 contains a 500-seed evaluation in `benchmarks/omniworld/competitors_bench.py`. That evaluation uses a single world definition with a different seed and a mixed regime. The ChronoLab design calls for 240 training and 200 unseen incidents across four tiers, different database schemas, shifted telemetry and longer decision windows. The new `chronolab_env.py::ChronoLab` can already run orders, claims, fraud and supplier events against the same open transaction. Its default dispute rate is fixed in `chronolab.py::arrivals`. No existing files, branch, private PR or Linear task supplied these two case sets. I checked the RL chapter, SDK index, existing workload, and the fitted model and ledger sources.

## Design

Follow the disjoint group rule in scikit-learn's `model_selection.StratifiedGroupKFold` and the repository's deterministic seeded rollouts. Reserve complete incident templates, physical schemas, rates and seed ranges for evaluation. Use integer case addresses to generate a stable, balanced assignment without loading a dataset into every interpreter. A different evaluation schema must change the actual SQLite columns. A changed schedule must reach the stream and defects rather than only changing a prompt. Keep service fault selection in the trusted case description until a service image provides the corresponding source files. No expected answers, tests, scores or holdout labels belong in the guest.

## Validation

Reject bad split names, out-of-range case numbers and invalid stream rates. Check all 440 cases, class counts, duplicates, deterministic replay, disjoint regimes and chargeback windows. Exercise the fitted guest with both fresh episodes and restoration to a clean interpreter. Compare the complete model and book after each trajectory. This measures reproducible workloads. Agent learning, service repairs and private reward evaluation require separate tests.
