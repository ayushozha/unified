# RL-12b · Keep double-entry settlements and the streaming model in one live transaction

## Baseline

Private main 81d8d91 has a floating-point treasury and a single-row opening debit and credit in `benchmarks/omniworld/omniworld_core.py`. `engine/src/chk21_bench.rs` checks standalone WAL accounts. Neither settles priced orders against inventory. The local `chronolab.py::open_stream` keeps one real database transaction open, but only the model registry has rows. The design calls for five additional linked tables, accounting entries posted by SQLite, and a branch that can settle an order while another rolls it back. I checked the design, domain notes, PRs and Linear for that work.

## Decision

Use a single paired journal entry with an integer amount in cents and distinct debit and credit account identifiers. A [SQLite trigger](https://www.sqlite.org/lang_createtrigger.html) posts both sides together. Another trigger handles inventory, sales, costs and incident state when a valid order is settled. Reject invalid totals, missing stock and duplicates. Creating the schema on an idle connection avoids the implicit commit of an open transaction during script execution. Open the existing streaming world against that connection, then use [savepoints](https://www.sqlite.org/lang_savepoint.html) for local undo. A complete VM rewind must restore both SQL and numerical state. Use a distinct physical column layout to support held-out exercises.

## Scope

Preserve all original callers of `open_stream`. Test integer arithmetic, idempotence, shortages, late settlements, invalid amounts, branch divergence, rollback, commit, and exact continuation in an unmodified WASIX guest. Compare replay with full-state restoration on identical transactions, checking journal contents, observations and model state. This step supplies public environment behavior. The private verifier and training loop remain separate. Do not treat public state summaries as a trusted score.
