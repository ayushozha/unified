# RL-12g · Score a terminal world in an independent interpreter

## Starting point

The private main tree at 81d8d91 contains `benchmarks/rl-bench/bench3_stability_and_cheating.py::eval_25_attacks`, which evaluates serialized output outside the guest. The OmniWorld frontier design requires a private SQLite check, holdout model evaluation and private pytest alongside a valid-command component. The RL chapter requires distinct memory, a read-only snapshot and separation of infrastructure faults. No existing private PR or matching project issue implemented that combination. On the current branch `benchmarks/omniworld/chronolab_tools.py::Session.respond` has the public history and `engine/src/py_vm.rs::ThreadWorldPool::snapshot_multi_instance` captures the running interpreter. `chronolab_ledger.py::schema` provides strict tables and posting triggers. The package index covers the SDK, while the standalone harness is outside the crate indexes.

## Design

Inspect a frozen terminal snapshot through a disposable child. Set the child's database to query-only, collect bounded public values, and drop the child. Keep the original interpreter, transaction, guest files and result independent. Send typed JSON data and the controller's case descriptor into a separate verifier Store and memory. Never mount the grader or holdout data in the agent. Never deserialize an agent pickle or open an agent-supplied database image.

Rebuild posting balances using the existing SQLite schema and compare seeded order terms, due dates, receipts, inventory and balances. Apply the live model's scaler and coefficients to a separate deterministic holdout and use scikit-learn's ROC AUC, a rank-based measure of discrimination. Run private pytest cases on the same restricted function contract in the private guest. Reset the grader between requests. Only the controller receives the component results. Keep invalid actions separate from input or infrastructure faults.

## Checks

Cover matched, failed and late settlements, changed account balances, invalid estimator state, classification boundaries, ineffective repairs, nonterminal input, deterministic regrading, distinct memory and the unchanged parent. Compare an independent grader instantiated by forking a clean snapshot with rewinding the same private executor. Report paired output hashes, complete service scoring time and both Darwin memory readings. This stage does not train a policy.
