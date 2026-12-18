# Work split: finishing the RL environments market

Written 2026-12-17. Scope: every unfinished capability the RL environments market depends on (specification sections 2, 4, 5, 6, 12 and 20, plus the parts of sections 1, 10, 11, 13 and 14 they need). The goal of this pass is code-complete with tests ("Implemented"). Measurement against competitors comes after, on a quiet machine.

How it was split: Codex keeps the families it already has branches and context for. Opus agents take the areas nobody has started. The check was `git for-each-ref refs/heads` in `main/` on 2026-12-17: no branch exists yet for any item in the Opus list.

## Rules both groups follow

1. Read `AGENTS.md` first. One sub-feature per branch, in a dated worktree, with the five gates.
2. Branch from `56c0e45f09`. Items with a `CTL-` ID branch from `docs/spec-unified-core`, because that is where those IDs are defined.
3. Stay in your own list. If your item needs a change in a file another item owns, stop and note it in your `01-research.md`. Do not make the change.
4. Put new code in new files or new crates wherever possible. Shared engine files (`vendor/wasmer-engine/lib/vm`, `lib/engine`, `lib/compiler*`) are edited by one agent at a time.
5. In the register, change only your own row. Do not reformat `capabilities.json`: write it with `json.dumps(data, indent=2)` and a final newline.
6. Edge-case and memory-card numbers come from a reserved block so branches do not collide: Codex uses `EC-200` to `EC-399` and `mem-200` to `mem-399`; Opus uses `EC-400` to `EC-599` and `mem-400` to `mem-599`.
7. Never mark a row Validated in this pass. The highest status is Implemented. Say plainly what was not run.
8. Never push to anything except `ayushozha/unified`. No pull requests until asked.

## Codex agents (20)

| # | ID | Work | Builds on |
| --- | --- | --- | --- |
| 1 | `RL-25` | Independent, model-driven attack on the private grading boundary | `feat/rl-25a-grader-integrity` |
| 2 | `RL-28` | Vending-Bench adapter, written against the public interface. Blocked on official evaluator access for the final check | `feat/rl-28a` to `rl-28d` |
| 3 | `CHK-12` | One script that runs the full Python create-and-rewind check on a physical Linux host. Blocked on a physical x86-64 and ARM64 machine to run it | `feat/chk-12a` to `chk-12c` |
| 4 | `INF-01` | Helm chart tested under the restricted pod security profile | `feat/inf-01-restricted-job` |
| 5 | `BENCH-05` | Finish the RL training benchmark suite | `feat/rl-12j`, `rl-12k` |
| 6 | `BENCH-06` | Finish the tree-RL benchmark suite | `feat/rl-13a-live-tree`, `rl-21-recovery` |
| 7 | `BENCH-12` | Finish the restricted-cluster benchmark suite | `feat/inf-01-restricted-job`, `inf-02a` |
| 8 | `INT-08` | SkyRL adapter | `feat/int-01-fusion-http`, `int-05-openenv` |
| 9 | `INT-09` | OpenRLHF remote reward server adapter | `feat/int-03-verl` |
| 10 | `INT-10` | NVIDIA NeMo Gym adapter | `feat/int-07-gymnasium` |
| 11 | `INT-11` | Tinker verifier hook | `feat/int-06-verifiers` |
| 12 | `INT-13` | Pydantic AI toolset | `feat/int-02-monty` |
| 13 | `INT-14` | LangGraph checkpointer on world snapshots | `feat/sdk-12-persistence` |
| 14 | `INT-15` | Dify sandbox replacement | `feat/int-01-fusion-http` |
| 15 | `INT-16` | E2B-compatible API gateway | `feat/int-01-fusion-http` |
| 16 | `INT-17` | Ray actor wrapper around the world pool | `feat/par-09b-pool-admission` |
| 17 | `INT-18` | OpenTelemetry spans and Prometheus metrics | `feat/inf-09b-worker-metrics` |
| 18 | `PAR-10` | NUMA-aware placement | `feat/rt-04-worker-placement` |
| 19 | `ENG-18` | Tiered compilation (Cranelift to LLVM) | `feat/eng-06a` to `eng-06d` |
| 20 | `ACC-04` | x86-64 AVX2 and AVX-512 code generation check on Linux | `feat/eng-06*`, `eng-13a-linux-omniworld` |

## Opus agents (50 slots: 31 builders, the rest reviewers)

Work goes in three waves because later items need earlier ones.

**Wave 1: no dependencies (start together)**

| # | ID | Work |
| --- | --- | --- |
| 1 | `CTL-01` | Single world lifecycle and state machine |
| 2 | `CTL-02` | One control API schema |
| 3 | `CTL-04` | Metadata and state store |
| 4 | `ACC-01` | Batched tool and token bridge to vLLM and SGLang, tested against a local stand-in server |
| 5 | `ACC-02` | Host tensor and embedding callouts |
| 6 | `ACC-03` | CPU governor for GPU nodes |
| 7 | `RL-19` | Trajectory and branch-tree export to Arrow and Parquet |
| 8 | `RL-20` | Versioned environment registry |
| 9 | `RL-26` | Hard-state snapshot mining and prioritized replay |
| 10 | `RL-27` | Binary frames for image and audio observations |
| 11 | `RL-16` | Multi-agent environments over the virtual network switch |
| 12 | `CHK-22` with `ENG-11` | Safepoint barrier so multi-threaded guests can be checkpointed |
| 13 | `CHK-20` | Mid-execution checkpoints (stack snapshot plus memory) |
| 14 | `DET-10` | Deterministic thread turns |
| 15 | `DET-12` | Numerical determinism rules and tests |
| 16 | `SEC-21` | Signed rollout receipts |
| 17 | `LNG-19` | Polars and PyArrow on WASIX |
| 18 to 22 | `LNG-18` | Package build farm, one agent per build system: PyO3, Cython, CMake, pure-C extensions, and the farm driver |
| 23 | `ENG-19` | Finish zero-copy buffers (exists on `feat/eng-19-zero-copy-buffers`) |

**Wave 2: needs wave 1**

| # | ID | Work | Needs |
| --- | --- | --- | --- |
| 24 | `RL-24` | Policy-versioned async rollout buffer | `ACC-01` |
| 25 | `PAR-07` | Join async execution to GPU batching | `ACC-01` |
| 26 | `SDK-16` | REST and gRPC server generated from the schema | `CTL-02` |
| 27 | `PAR-11` | Distributed worker pools | `CTL-01`, `CTL-04` |

**Wave 3: needs wave 2**

| # | ID | Work | Needs |
| --- | --- | --- | --- |
| 28 | `PAR-15` | Retry lost work from the last checkpoint | `PAR-11` |
| 29 | `PAR-14` | Move an environment between machines | `PAR-11` |
| 30 | `PAR-12` with `PAR-13` | Autoscaling and overflow to other pools | `PAR-11` |
| 31 | `BENCH-16` | Cluster cost benchmark harness. Blocked on an 8xH100 node to run it | `ACC-01`, `RL-24` |

`ACC-05` (RDMA checkpoint streaming, P2) is left out of this pass: it cannot be exercised without RDMA hardware.

**Reviewers.** One reviewer agent per three builders. A reviewer reads the branch diff and the records, re-runs the tests, and reports false claims. It is given the code, not the builder's summary.

## Blocked on the owner

- A physical Linux machine (x86-64 and ARM64) for `CHK-12`.
- GPU access for measuring `ACC-01`, `RL-24`, `PAR-07`; an 8xH100 node for `BENCH-16`.
- Official Vending-Bench evaluator access for `RL-28`.
- Design choices for `CTL-01`, `CTL-02` and `CTL-04` before wave 2 starts: which store, which API definition language.

## Known limits of this plan

- This Mac compiles for roughly 10 to 15 agents at once before builds stall. Seventy agents need more machines or cloud runners.
- Around 50 branches will all touch the register and changelog. One integrator merges them in order after the pass.
