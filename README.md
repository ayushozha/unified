# Unified Execution Infrastructure Lab (`ayushozha/unified`)

Standalone research, runtime engineering, blast-radius evaluation, and benchmarking monorepo for **Wasmer 8 Unified Execution Infrastructure** (**273 capabilities** across 20 subsystems + **18 flagship benchmark suites**).

> **Isolation Notice:** This repository is strictly isolated under `ayushozha/unified`. Nothing in this repository pushes to or opens PRs against `wasmerio/*`.

## Start Here (Agents & Contributors)

1. Read **[AGENTS.md](AGENTS.md)** (`CLAUDE.md`) for the mandatory **Read-Before-Acting** sequence and **5-Gate Sub-Feature PR Lifecycle**.
2. Read **[knowledge-base/README.md](knowledge-base/README.md)** for the 3-layer agent memory system, domain chapters, and generated crate/function index.
3. Read **[SPECIFICATION.md](SPECIFICATION.md)** and **[knowledge-base/repo-gap-audit.md](knowledge-base/repo-gap-audit.md)** for all **273 capability requirements** and their live 5-status audit (`Not Implemented`, `Partially Implemented`, `Needs Fixing`, `Implemented`, `Validated`).
4. Read **[knowledge-base/blast-radius-and-edge-cases.md](knowledge-base/blast-radius-and-edge-cases.md)** before modifying `vendor/wasmer-engine` or `vendor/wasmer-next`.

## Repository Layout

| Path | Purpose |
| --- | --- |
| `AGENTS.md` / `CLAUDE.md` | Mandatory agent rules, upstream isolation guardrails, worktree + atomic PR workflow |
| `SPECIFICATION.md` | Master 273-capability & 18-benchmark specification |
| `knowledge-base/` | 3-layer agent memory (`memory/`, `domains/`, `index/`, `data/capabilities.json`, `repo-gap-audit.md`, `blast-radius-and-edge-cases.md`, `conventions.md`, `data-contracts.md`, `CHANGELOG.md`) |
| `schemas/` | Strict JSON schemas for capability tracking, benchmark experiments, and 8-dimension blast-radius evaluations |
| `records/<SUBFEATURE_ID>/` | Per-PR research notes (`01-research.md`), measured benchmark data (`02-experiment-and-benchmark.json`), and blast-radius reports (`03-blast-radius.json` + `.md`) |
| `tools/` | `gen_index.py` (crate/file/function static analyzer) and `verify_pr_gates.py` (5-gate PR validator) |
| `scripts/` | `install_git_guards.sh` (`pre-push` safety hook) and `setup_fixtures.sh` (unmodified WASIX CPython 3.13.15 + stdlib fixture builder) |
| `vendor/wasmer-engine/` | Vendored `wasmer-engine` baseline (`17118add9a` — PR `#196` Mach-O file-backed loader) |
| `vendor/wasmer-next/` | Vendored `wasmer-next` baseline (`c460f4a6c5` — WASIX exec + WLK `0.0.2`), patched locally to build against `../wasmer-engine` |
| `benchmarks/` | Reproducible benchmark suites (`forge-1m/`, `rl-bench/`, `omniworld/`, and per-capability experiments) |
