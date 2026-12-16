# AGENTS.md — Unified Execution Infrastructure Lab (`ayushozha/unified`)

Applies to **every** coding agent (Claude Code, Codex, Antigravity, subagents) and human contributor working anywhere under `~/Desktop/01 Wasmer/unified/`.

---

## Rule 0: Absolute Upstream Isolation (NON-NEGOTIABLE)

1. **NEVER push, fetch-push, or open a PR/issue against `wasmerio/*`** (`wasmerio/wasmer-engine`, `wasmerio/wasmer-runtime`, `wasmerio/wasmer-next`, `wasmerio/wasmer`, `wasmerio/backend`).
2. The **only** permitted Git remote is **`https://github.com/ayushozha/unified.git`**.
3. Every worktree MUST run `./scripts/install_git_guards.sh` upon creation to enforce the hard `pre-push` block.
4. All engine modifications happen inside our vendored trees (`vendor/wasmer-engine/` and `vendor/wasmer-next/`) via small, revertable sub-feature PRs on `ayushozha/unified`.

---

## Rule 1: Read Memory Before Acting (Mandatory Boot Sequence)

Never write code from guesswork. Before touching any file, read in this exact order:

1. **`AGENTS.md`** (this file) — isolation, worktree workflow, and the 5-Gate Sub-Feature Lifecycle.
2. **`knowledge-base/README.md`** & **`knowledge-base/conventions.md`** — repo map, Rust/VM safety rules, and benchmark measurement rules.
3. **`knowledge-base/memory/MEMORY.md`** — verified hardware/engine invariants and hard traps discovered in prior experiments.
4. **`SPECIFICATION.md`** & **`knowledge-base/repo-gap-audit.md`** (backed by `knowledge-base/data/capabilities.json`) — all **273 capabilities** and **18 benchmark suites** with their 5-status audit (`Not Implemented | Partially Implemented | Needs Fixing | Implemented | Validated`).
5. **`knowledge-base/domains/<domain>.md`** — the domain chapter for the subsystem you are touching.
6. **`knowledge-base/index/<crate>/README.md`** — the generated file & function flag index for every crate you plan to edit, followed by reading the actual source file on `main`.
7. **`knowledge-base/blast-radius-and-edge-cases.md`** & **`knowledge-base/data-contracts.md`** — every known edge case and the exact JSON/Markdown data files your PR must produce.

Before coding, write down what already exists (exact file + function), what gap your sub-feature fills, and its expected blast radius in `records/<SUBFEATURE_ID>/01-research.md`.

---

## Rule 2: One Atomic Sub-Feature per PR + Constant Granular Commits

We build for **100% traceability and 1-click revertability**:

1. **Decompose every capability into atomic sub-features:** Do not bundle `CHK-02`, `CHK-03`, and `CHK-04` into one giant PR. Break them into sub-features (e.g., `CHK-02a`, `CHK-02b`, or `CHK-02` if self-contained and `<300` LOC) so any regression can be reverted independently via `git revert -m 1 <merge_sha>` without losing unrelated work.
2. **Work in a dated sibling worktree beside `main/`:**
   ```bash
   cd "/Users/ayush/Desktop/01 Wasmer/unified/main"
   git fetch origin main && git checkout main && git pull --ff-only origin main
   git worktree add "../2026-12-15-chk-02-internal-globals" -b "feat/chk-02-internal-globals" main
   ../2026-12-15-chk-02-internal-globals/scripts/install_git_guards.sh
   ```
3. **Commit constantly at every logical step** (minimum 4–5 atomic commits per sub-feature PR):
   - `docs(<id>): research upstream baseline and pre-code blast-radius plan`
   - `feat(<id>): <minimal engine or runtime change>`
   - `test(<id>): <unit, property, and adversarial fault/trap tests>`
   - `bench(<id>): <reproducible experiment, before/after benchmark JSON, and post-code blast-radius report>`
   - `docs(memory): refresh crate index, capability status, edge-cases, and changelog for <id>`

---

## Rule 3: The Mandatory 5-Gate Sub-Feature Lifecycle

No PR on `ayushozha/unified` may be merged until all 5 gates pass (`python3 tools/verify_pr_gates.py <SUBFEATURE_ID>`):

| Gate | Required Artifact in `records/<SUBFEATURE_ID>/` | What It Must Prove |
| --- | --- | --- |
| **Gate 1 — Research** | `01-research.md` | Exact upstream files/functions inspected, why existing code is insufficient, alternatives considered, and exact design chosen. |
| **Gate 2 — Implementation & Tests** | Source + unit/integration tests | Clean compilation (`~/.cargo/bin/cargo +nightly`), zero new `unwrap()`/`panic!()` on guest-controlled inputs, deterministic behavior, and trap/error tests. |
| **Gate 3 — Experiment & Benchmark** | `02-experiment-and-benchmark.json` (validates against `schemas/experiment_result.schema.json`) | Measured `before` vs. `after` latency (`p50`, `p95`, `p99`), throughput, physical memory (`ri_phys_footprint` AND `RSS`), correctness/SHA-256 parity, and runnable reproduction command. |
| **Gate 4 — Blast-Radius Evaluation** | `03-blast-radius.json` + `03-blast-radius.md` (validates against `schemas/blast_radius.schema.json`) | Explicit audit across all **8 Blast-Radius Dimensions**: (1) Memory/MMU & Leak Safety, (2) Determinism & Cross-Branch State Isolation, (3) Security/Sandbox Escape Surface, (4) Cross-Platform (`macOS arm64` / `Linux x86_64` / `Linux arm64`), (5) Compiler Tiers (`Cranelift`/`LLVM`/`Singlepass`), (6) Public API / C-API / WASIX ABI Stability, (7) Hot-Path Tail-Latency Regression Check, and (8) 1-Command Revert Verification. |
| **Gate 5 — Memory & Index Sync** | Updated `knowledge-base/` + `tools/gen_index.py` | Regenerated `knowledge-base/index/`, updated status in `knowledge-base/data/capabilities.json` & `knowledge-base/repo-gap-audit.md`, new findings added to `knowledge-base/memory/` and `blast-radius-and-edge-cases.md`, and entry appended to `knowledge-base/CHANGELOG.md`. |

---

## Rule 4: Toolchain & Measurement Rules on This Mac

- **Rust Toolchain:** Always prepend `~/.cargo/bin` ahead of Homebrew (`export PATH="$HOME/.cargo/bin:$PATH"`) and use `cargo +nightly` (or `+1.99`) because `wasmer-engine 8.0.0-alpha.4` / `cranelift 0.139` requires `rustc >= 1.99`.
- **Uncontested CPU Benchmarking:** Never run two benchmark suites in parallel on the 16-core Apple M3 Max; measure `before` and `after` sequentially on uncontested cores.
- **Physical Memory Accounting on macOS:** Always report **both** Darwin kernel `ri_phys_footprint` (`proc_pid_rusage(RUSAGE_INFO_V2)`) and `RSS`, and explicitly note if macOS background memory compression reclaims prior stage allocations during long runs.
- **Plain Human English:** Write all `.md` reports, PR descriptions, and memory cards in clear, direct, everyday English—separate measured facts from hypotheses, and never hide regressions or limitations.
