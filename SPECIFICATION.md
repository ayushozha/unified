# Wasmer 8 — Unified Execution Infrastructure Master Specification

**Total Capabilities Tracked:** `350` (`220` baseline + `130` extended, zero features cut) · **Benchmark Suites:** `24` · **Last Updated:** `2026-12-17T22:45:00Z`

> Machine-readable source of truth: [`knowledge-base/data/capabilities.json`](knowledge-base/data/capabilities.json). Re-render with `python3 tools/render_gap_audit.py`.

## How the sections fit together

Sections 1, 2, 4, 5, 10, 14, 15, 16, 17 are the shared core: one engine, one control plane, one plugin interface, one GPU interface and one event system. Every other section is a thin layer that reuses the core. A market is served by combining sections, not by building a separate product.

| # | Market | Built from sections | Capabilities | Validated | Not started |
| --- | --- | --- | ---: | ---: | ---: |
| 1 | RL environments and AI evals | 2, 4, 5, 6, 12 | 99 | 69 | 22 |
| 2 | AI training and SFT | 6, 16, 20 | 44 | 20 | 17 |
| 3 | Always-on agents and AI infrastructure | 7, 14, 17 | 40 | 5 | 31 |
| 4 | Real-time systems and finance | 8, 9 | 30 | 11 | 13 |
| 5 | Durable computing | 2, 7, 17 | 58 | 28 | 24 |
| 6 | Secure sandboxes | 1, 10 | 47 | 31 | 10 |
| 7 | WebGPU and distributed inference | 16, 20 | 16 | 0 | 12 |
| 8 | AI app generators | 3, 18 | 32 | 14 | 11 |
| 9 | Embedded systems and local AI | 16, 24 | 21 | 0 | 17 |
| 10 | AAA gaming and cross-platform execution | 16, 25 | 19 | 0 | 16 |
| 11 | AI browsers | 19 | 6 | 0 | 6 |
| 12 | Workflow execution infrastructure | 7, 17, 21 | 40 | 5 | 31 |
| 13 | Programmable infrastructure for SaaS | 11, 13, 14, 15 | 49 | 18 | 26 |
| 14 | Real-time data processing | 5, 8, 17, 22 | 43 | 15 | 26 |
| 15 | Synthetic data generation and verification | 4, 6, 23 | 47 | 30 | 12 |

## 1. Core Execution Engine

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `ENG-01` | **Dynamic memory allocation** | Remove unnecessary virtual memory reservations for bounded workloads. | `P0` | `P0-Launch` | **Validated** |
| `ENG-02` | **Lightweight instances** | Reduce memory overhead per execution environment. | `P0` | `P0-Launch` | **Validated** |
| `ENG-03` | **Shared runtime memory** | Share unchanged runtime and library memory across environments. | `P0` | `P0-Launch` | **Validated** |
| `ENG-04` | **Hardware Copy-on-Write** | Copy memory pages only when environments modify them. | `P0` | `P0-Launch` | **Validated** |
| `ENG-05` | **Fast initialization** | Optimize cold and warm environment startup. | `P0` | `P0-Launch` | **Validated** |
| `ENG-06` | **Compiler optimization** | Evaluate Cranelift, LLVM and Singlepass defaults by workload. | `P0` | `P0-Launch` | **Validated** |
| `ENG-07` | **Precompiled artifacts** | Load compiled applications without recompiling them. | `P0` | `P0-Launch` | **Validated** |
| `ENG-08` | **Pre-initialized runtime images** | Start Python and other runtimes with libraries already loaded. | `P0` | `P0-Launch` | **Validated** |
| `ENG-09` | **Dynamic linking** | Support dynamically loaded native libraries and their dependencies. | `P0` | `P0-Launch` | **Validated** |
| `ENG-10` | **Instance pooling** | Reuse execution instances across independent environments. | `P0` | `P0-Launch` | **Validated** |
| `ENG-11` | **Multithreading** | Support threaded applications and numerical libraries. | `P1` | `P1` | **Implemented** |
| `ENG-12` | **SIMD optimization** | Accelerate numerical calculations, simulations and data processing. | `P1` | `P1` | **Validated** |
| `ENG-13` | **Cross-platform execution** | Support Linux x86-64, Linux ARM64 and macOS ARM64. | `P0` | `P0-Launch` | **Implemented** |
| `ENG-14` | **Memory reclamation** | Efficiently release unused memory and execution resources. | `P0` | `P0-Launch` | **Validated** |
| `ENG-15` | **Decoupled code/table sharing (World-Slot Multiplexing)** | Share immutable VMCallerCheckedAnyfunc & table metadata across worlds. | `P0` | `P0-Launch` | **Validated** |
| `ENG-16` | **StoreObjects freelist & dynamic table budgets** | Recycle dropped Store handles and remove hardcoded 1M max_table_elements ceiling. | `P0` | `P0-Launch` | **Validated** |
| `ENG-17` | **Deterministic instruction-fuel metering** | Low-overhead Cranelift basic-block fuel counter (<5% overhead). | `P0` | `P0-Launch` | **Validated** |
| `ENG-18` | **Tiered compilation (Cranelift -> LLVM)** | Start fast with Cranelift/cached artifacts and hot-promote loops to LLVM. | `P1` | `P1` | **Not Implemented** |
| `ENG-19` | **Zero-copy Host-Guest Arrow / DLPack buffers** | Pass large arrays/tensors across host-guest boundary without serialization. | `P0` | `P0-Scale` | **Not Implemented** |
| `ENG-20` | **Content-addressed multi-process artifact cache** | Lock-free disk cache for precompiled .wasmu Mach-O/ELF files. | `P0` | `P0-Scale` | **Validated** |
| `ENG-21` | **64-bit WebAssembly (Memory64)** | Support single analytics/compiler sandboxes requiring >4 GiB RAM. | `P2` | `P2` | **Partially Implemented** |
| `ENG-22` | **Isomorphic Browser + Server execution** | Run identical WASIX binaries in browser Wasm and server/Edge Wasmer 8. | `P1` | `P1` | **Partially Implemented** |

## 2. Checkpointing & Time-Travel Engine

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `CHK-01` | **Complete memory snapshots** | Save the entire application's memory state. | `P0` | `P0-Launch` | **Validated** |
| `CHK-02` | **Internal mutable globals** | Save and restore internal Wasm variables without modifying binaries. | `P0` | `P0-Launch` | **Validated** |
| `CHK-03` | **Function table snapshots** | Preserve function references and dynamically linked calls. | `P0` | `P0-Launch` | **Validated** |
| `CHK-04` | **Multi-instance checkpointing** | Snapshot Python and all dynamically loaded libraries together. | `P0` | `P0-Launch` | **Validated** |
| `CHK-05` | **Filesystem snapshots** | Preserve files, directories and pending changes. | `P0` | `P0-Launch` | **Validated** |
| `CHK-06` | **File descriptor restoration** | Preserve open files and supported resource handles. | `P0` | `P0-Launch` | **Validated** |
| `CHK-07` | **Instant reset** | Restore an environment to its initial state. | `P0` | `P0-Launch` | **Validated** |
| `CHK-08` | **Environment branching** | Duplicate an existing environment into independent copies. | `P0` | `P0-Launch` | **Validated** |
| `CHK-09` | **Environment rewind** | Restore an earlier execution state. | `P0` | `P0-Launch` | **Validated** |
| `CHK-10` | **Recursive branching** | Support branches that create additional branches. | `P0` | `P0-Launch` | **Validated** |
| `CHK-11` | **Dirty-page tracking** | Identify and restore only modified memory pages. | `P0` | `P0-Launch` | **Validated** |
| `CHK-12` | **Linux-native CoW** | Implement efficient checkpointing on production Linux infrastructure. | `P0` | `P0-Launch` | **Partially Implemented** |
| `CHK-13` | **Persistent checkpoints** | Save environments to disk or object storage. | `P1` | `P1` | **Validated** |
| `CHK-14` | **Incremental checkpoints** | Store only changes since the previous checkpoint. | `P1` | `P1` | **Validated** |
| `CHK-15` | **Checkpoint compression** | Reduce storage and network transfer costs. | `P1` | `P1` | **Validated** |
| `CHK-16` | **Cross-machine restoration** | Move supported environments between compatible machines. | `P1` | `P1` | **Validated** |
| `CHK-17` | **Network snapshots** | Preserve virtual connections and pending messages. | `P1` | `P1` | **Validated** |
| `CHK-18` | **Multi-environment snapshots** | Save and restore entire interconnected systems consistently. | `P1` | `P1` | **Validated** |
| `CHK-19` | **Snapshot versioning** | Manage compatibility between runtime and application versions. | `P1` | `P1` | **Validated** |
| `CHK-20` | **Mid-execution checkpointing** | Snapshot applications beyond safe execution boundaries. | `P2` | `P2` | **Partially Implemented** |
| `CHK-21` | **File-backed SQLite / DuckDB WAL CoW safety** | Preserve file-backed DB WAL and lock states cleanly across branches. | `P0` | `P0-Scale` | **Validated** |
| `CHK-22` | **Multi-thread barrier quiescence** | Park guest worker threads safely before snapshot/rewind. | `P1` | `P1` | **Not Implemented** |
| `CHK-23` | **Content-addressed checkpoint DAG store** | Deduplicate 4KB/16KB chunks across 100k+ saved world snapshots. | `P1` | `P1` | **Validated** |
| `CHK-24` | **Controlled post-fork entropy re-seeding** | Support deterministic replay (reseed=False) and stochastic MCTS (reseed=True). | `P0` | `P0-Launch` | **Validated** |
| `CHK-25` | **Time-travel state diff inspector** | Diff two branched worlds (SQLite rows, Python vars, VFS files). | `P1` | `P1` | **Validated** |
| `CHK-26` | **Ephemeral token & socket scrubbing on restore** | Scrub expired external leases/tokens when waking persistent snapshots. | `P1` | `P1` | **Validated** |

## 3. Language & Library Compatibility

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `LNG-01` | **Python** | CPython 3.13 and standard library. | `P0` | `P0-Launch` | **Validated** |
| `LNG-02` | **Numerical computing** | NumPy, SciPy. | `P0` | `P0-Launch` | **Validated** |
| `LNG-03` | **Data processing** | pandas, DuckDB. | `P0` | `P0-Launch` | **Validated** |
| `LNG-04` | **Machine learning** | scikit-learn. | `P0` | `P0-Launch` | **Validated** |
| `LNG-05` | **Databases** | SQLite, SQLAlchemy. | `P0` | `P0-Launch` | **Validated** |
| `LNG-06` | **Data validation** | Pydantic, pydantic-core. | `P0` | `P0-Launch` | **Validated** |
| `LNG-07` | **Mathematical verification** | SymPy. | `P0` | `P0-Launch` | **Validated** |
| `LNG-08` | **Testing** | pytest, Hypothesis. | `P0` | `P0-Launch` | **Validated** |
| `LNG-09` | **Web applications** | FastAPI, Starlette, supported ASGI execution. | `P0` | `P0-Launch` | **Validated** |
| `LNG-10` | **Serialization** | orjson, standard JSON, binary serialization. | `P1` | `P1` | **Partially Implemented** |
| `LNG-11` | **Code analysis** | Tree-sitter, regex. | `P1` | `P1` | **Not Implemented** |
| `LNG-12` | **JavaScript/TypeScript** | Node.js, QuickJS. | `P1` | `P1` | **Partially Implemented** |
| `LNG-13` | **Systems languages** | C, C++, Rust. | `P0` | `P0-Launch` | **Validated** |
| `LNG-14` | **Additional runtimes** | Go, Lua and PHP. | `P2` | `P2` | **Partially Implemented** |
| `LNG-15` | **Package distribution** | Precompiled WASIX wheels through Anybuild and Registry. | `P0` | `P0-Scale` | **Partially Implemented** |
| `LNG-16` | **Dependency compatibility** | Automated testing of complete dependency trees. | `P0` | `P0-Scale` | **Not Implemented** |
| `LNG-17` | **Unmodified package branching** | Snapshot standard packages without binary patching. | `P0` | `P0-Launch` | **Validated** |
| `LNG-18` | **Automated Anybuild PyPI-to-WASIX wheel farm** | Compile customer requirements.txt C/Cython/Fortran/PyO3 wheels into pip index. | `P0` | `P0-Scale` | **Not Implemented** |
| `LNG-19` | **Columnar dataframes (Polars, PyArrow)** | Polars and PyArrow WASIX support. | `P1` | `P1` | **Not Implemented** |
| `LNG-20` | **Python HTTP & async client stack** | httpx, requests, urllib3, aiohttp, websockets + TLS. | `P0` | `P0-Launch` | **Validated** |
| `LNG-21` | **Zero-socket in-memory ASGI / WSGI bridge** | Call FastAPI/Flask endpoints via shared memory (<20 us/turn). | `P0` | `P0-Launch` | **Partially Implemented** |
| `LNG-22` | **Enterprise Office, PDF & HTML libraries** | openpyxl, pypdf, python-docx, Pillow, lxml, BeautifulSoup4. | `P1` | `P1` | **Not Implemented** |
| `LNG-23` | **Pure-WASIX POSIX shell & coding CLI bundle** | dash/brush + git, ripgrep, jq, sed, awk, patch, diff, tar in WASIX. | `P0` | `P0-Launch` | **Validated** |
| `LNG-24` | **External DB wire drivers** | psycopg, redis-py, MySQL wire clients. | `P1` | `P1` | **Not Implemented** |
| `LNG-25` | **Compiled SIMD physics & robotics engines** | MuJoCo-C, Box2D, Rapier3D compiled to SIMD Wasm. | `P1` | `P1` | **Partially Implemented** |

## 4. Deterministic Execution & Virtual Environment

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `DET-01` | **Virtual clocks** | Reproduce time-dependent behavior. | `P0` | `P0-Launch` | **Validated** |
| `DET-02` | **Seeded randomness** | Reproduce randomized environment outcomes. | `P0` | `P0-Launch` | **Validated** |
| `DET-03` | **RNG state restoration** | Preserve randomness across snapshots and branches. | `P0` | `P0-Launch` | **Validated** |
| `DET-04` | **Deterministic replay** | Reproduce previous execution using recorded actions. | `P0` | `P0-Launch` | **Validated** |
| `DET-05` | **Event recording** | Record inputs, outputs and state changes. | `P1` | `P1` | **Validated** |
| `DET-06` | **Virtual filesystem** | Isolate application files and support overlays. | `P0` | `P0-Launch` | **Validated** |
| `DET-07` | **Virtual networking** | Connect environments without requiring host ports. | `P1` | `P1` | **Validated** |
| `DET-08` | **Network event replay** | Reproduce recorded network interactions. | `P1` | `P1` | **Validated** |
| `DET-09` | **State fingerprinting** | Verify that restored environments match their original state. | `P0` | `P0-Launch` | **Validated** |
| `DET-10` | **Deterministic scheduling** | Control supported concurrency behavior for reproducibility. | `P1` | `P1` | **Partially Implemented** |
| `DET-11` | **Host callback recording** | Record external host interactions for supported replay. | `P1` | `P1` | **Validated** |
| `DET-12` | **Controlled numerical determinism** | Define reproducibility guarantees across architectures and libraries. | `P1` | `P1` | **Partially Implemented** |

## 5. Parallel & Distributed Execution

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `PAR-01` | **Parallel sandbox execution** | Run independent workloads simultaneously. | `P0` | `P0-Launch` | **Validated** |
| `PAR-02` | **Vectorized environments** | Execute groups of RL environments together. | `P0` | `P0-Launch` | **Validated** |
| `PAR-03` | **Batch stepping** | Execute thousands of environment actions through one API. | `P0` | `P0-Launch` | **Validated** |
| `PAR-04` | **Batch verification** | Grade large groups of AI-generated outputs. | `P0` | `P0-Launch` | **Validated** |
| `PAR-05` | **Shared-memory communication** | Avoid unnecessary HTTP and serialization overhead. | `P0` | `P0-Launch` | **Validated** |
| `PAR-06` | **Work-stealing scheduler** | Distribute work efficiently across CPU cores. | `P1` | `P1` | **Validated** |
| `PAR-07` | **Asynchronous execution** | Avoid blocking workers while environments wait. | `P0` | `P0-Scale` | **Implemented** |
| `PAR-08` | **Priority scheduling** | Prioritize urgent or latency-sensitive workloads. | `P1` | `P1` | **Validated** |
| `PAR-09` | **Backpressure** | Prevent overloaded workers from accepting unlimited work. | `P1` | `P1` | **Validated** |
| `PAR-10` | **NUMA-aware scheduling** | Optimize execution on large production servers. | `P1` | `P1` | **Not Implemented** |
| `PAR-11` | **Distributed worker pools** | Execute environments across multiple machines. | `P1` | `P1` | **Not Implemented** |
| `PAR-12` | **Autoscaling** | Adjust capacity according to workload demand. | `P1` | `P1` | **Not Implemented** |
| `PAR-13` | **Elastic cloud bursting** | Move excess workloads to additional infrastructure. | `P2` | `P2` | **Not Implemented** |
| `PAR-14` | **Environment migration** | Move supported environment state between workers. | `P1` | `P1` | **Not Implemented** |
| `PAR-15` | **Failure recovery** | Recover workloads after worker or machine failures. | `P1` | `P1` | **Not Implemented** |

## 6. Reinforcement Learning Infrastructure

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `RL-01` | **Environment lifecycle** | Create, reset, step and close environments. | `P0` | `P0-Launch` | **Validated** |
| `RL-02` | **Observation interface** | Return environment observations to models. | `P0` | `P0-Launch` | **Validated** |
| `RL-03` | **Action interface** | Execute model-generated actions. | `P0` | `P0-Launch` | **Validated** |
| `RL-04` | **Stateful multi-turn execution** | Maintain environment state throughout long episodes. | `P0` | `P0-Launch` | **Validated** |
| `RL-05` | **Parallel rollouts** | Run multiple attempts at the same task. | `P0` | `P0-Launch` | **Validated** |
| `RL-06` | **Reward execution** | Calculate rewards using deterministic grading code. | `P0` | `P0-Launch` | **Validated** |
| `RL-07` | **Private verifiers** | Isolate grading rules from the agent. | `P0` | `P0-Launch` | **Validated** |
| `RL-08` | **Trajectory collection** | Record actions, observations, rewards and outcomes. | `P0` | `P0-Launch` | **Validated** |
| `RL-09` | **Infrastructure fault handling** | Distinguish runtime failures from incorrect AI answers. | `P0` | `P0-Launch` | **Validated** |
| `RL-10` | **Grouped rollout execution** | Support GRPO-style groups of attempts. | `P0` | `P0-Launch` | **Validated** |
| `RL-11` | **PPO integration** | Support policy-gradient training frameworks. | `P0` | `P0-Launch` | **Validated** |
| `RL-12` | **GRPO integration** | Support language-model post-training. | `P0` | `P0-Launch` | **Validated** |
| `RL-13` | **Tree-GRPO support** | Enable branching-based training algorithms. | `P1` | `P0-Launch` | **Validated** |
| `RL-14` | **MCTS support** | Explore alternative decisions through tree search. | `P1` | `P1` | **Validated** |
| `RL-15` | **Long-horizon episodes** | Support thousands of sequential actions. | `P0` | `P0-Launch` | **Validated** |
| `RL-16` | **Multi-agent environments** | Support cooperating and competing agents. | `P1` | `P1` | **Partially Implemented** |
| `RL-17` | **Branch pruning** | Limit computational growth when exploring alternatives. | `P1` | `P1` | **Validated** |
| `RL-18` | **Reward parity testing** | Verify equivalent rewards across execution backends. | `P0` | `P0-Launch` | **Validated** |
| `RL-19` | **Replay datasets** | Export recorded trajectories for debugging and training. | `P1` | `P1` | **Not Implemented** |
| `RL-20` | **Environment registry** | Distribute reusable RL environments and verifiers. | `P1` | `P1` | **Not Implemented** |
| `RL-21` | **Dead-group hindsight rewind rescue** | Rewind all-zero failed GRPO groups 1-2 turns to salvage gradients. | `P1` | `P1` | **Validated** |
| `RL-22` | **Step-level counterfactual credit (Vine-GRPO)** | Turn-local group advantages via live branching without separate PRM. | `P1` | `P1` | **Validated** |
| `RL-23` | **Sandboxed host tool & sub-LLM RPC** | Yield from Wasm to call host tools/LLMs with replay logging. | `P0` | `P0-Launch` | **Validated** |
| `RL-24` | **Async off-policy rollout buffer** | Decouple CPU environment stepping from GPU token generation waves. | `P0` | `P0-Scale` | **Not Implemented** |
| `RL-25` | **Anti-reward-hacking canary & monkey-patch traps** | Detect sys._getframe, builtins tampering, and test snooping. | `P0` | `P0-Launch` | **Partially Implemented** |
| `RL-26` | **Hard-state snapshot mining (Failure Bank)** | Archive high-uncertainty mid-episode snapshots as future start states. | `P1` | `P1` | **Not Implemented** |
| `RL-27` | **Multi-modal binary observation framing** | Zero-copy PNG/canvas/audio/chart observation buffers. | `P2` | `P2` | **Not Implemented** |
| `RL-28` | **Turnkey public leaderboard adapters** | Adapters for LiveCodeBench, MATH-500, BFCL, Tau-bench, Vending-Bench. | `P0` | `P0-Launch` | **Partially Implemented** |

## 7. Long-Horizon Agent Infrastructure

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `AGT-01` | **Persistent agent environments** | Run agents continuously for hours, days or weeks. | `P0` | `P0-Scale` | **Not Implemented** |
| `AGT-02` | **Durable execution** | Resume agents after interruptions. | `P0` | `P0-Scale` | **Not Implemented** |
| `AGT-03` | **Suspend and resume** | Pause inactive agents without losing their state. | `P0` | `P0-Scale` | **Partially Implemented** |
| `AGT-04` | **Automatic checkpointing** | Save agent progress periodically. | `P0` | `P0-Scale` | **Not Implemented** |
| `AGT-05` | **Agent recovery** | Restore the last valid checkpoint after failure. | `P0` | `P0-Scale` | **Partially Implemented** |
| `AGT-06` | **Persistent workspaces** | Preserve code, files and databases. | `P0` | `P0-Scale` | **Partially Implemented** |
| `AGT-07` | **Tool execution** | Execute Python, shell-compatible operations, SQL and APIs. | `P0` | `P0-Launch` | **Validated** |
| `AGT-08` | **External tool connectivity** | Connect agents to approved external services. | `P1` | `P1` | **Validated** |
| `AGT-09` | **MCP integration** | Provide standardized access to external tools. | `P1` | `P1` | **Not Implemented** |
| `AGT-10` | **Agent branching** | Explore alternative approaches without losing progress. | `P1` | `P1` | **Validated** |
| `AGT-11` | **Multi-agent orchestration** | Coordinate multiple autonomous agents. | `P1` | `P1` | **Not Implemented** |
| `AGT-12` | **Agent messaging** | Allow agents to communicate and exchange results. | `P1` | `P1` | **Partially Implemented** |
| `AGT-13` | **Event-driven execution** | Wake agents when external events occur. | `P1` | `P1` | **Not Implemented** |
| `AGT-14` | **Scheduled execution** | Run agents periodically or at specific times. | `P1` | `P1` | **Not Implemented** |
| `AGT-15` | **Human approval gates** | Pause before sensitive or irreversible actions. | `P1` | `P1` | **Not Implemented** |
| `AGT-16` | **Idempotent tool execution** | Prevent duplicate external actions during retries. | `P0` | `P0-Scale` | **Not Implemented** |
| `AGT-17` | **Side-effect tracking** | Record external actions that cannot be rewound. | `P0` | `P0-Scale` | **Not Implemented** |
| `AGT-18` | **Transaction compensation** | Support corrective actions when workflows fail. | `P1` | `P1` | **Not Implemented** |
| `AGT-19` | **Agent resource budgets** | Limit CPU, memory, time and tool consumption. | `P0` | `P0-Launch` | **Validated** |
| `AGT-20` | **Persistent execution history** | Inspect and debug long-running agent activity. | `P1` | `P1` | **Not Implemented** |
| `AGT-21` | **Scale-to-zero hibernation (0 MB idle RAM)** | Page inactive agents to NVMe/S3 and wake in <10 ms. | `P0` | `P0-Scale` | **Not Implemented** |
| `AGT-22` | **Outbound HTTP cassette proxy & idempotency gateway** | Record external HTTP calls and short-circuit duplicates on recovery. | `P0` | `P0-Scale` | **Not Implemented** |
| `AGT-23` | **Speculative dry-run world fork** | Test risky code/SQL edits on a CoW clone before live commit. | `P1` | `P1` | **Not Implemented** |
| `AGT-24` | **Live code & schema hot-migration** | Upgrade agent code without wiping persisted workspace state. | `P1` | `P1` | **Not Implemented** |
| `AGT-25` | **Zero-secret host credential broker** | Inject OAuth/API headers outside guest Wasm memory. | `P0` | `P0-Launch` | **Validated** |

## 8. Real-Time Execution Infrastructure

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `RT-01` | **Low-latency execution** | Minimize execution overhead. | `P0` | `P0-Launch` | **Validated** |
| `RT-02` | **Predictable tail latency** | Reduce unexpected latency spikes. | `P0` | `P0-Launch` | **Validated** |
| `RT-03` | **Preallocated memory** | Avoid expensive allocations during critical execution. | `P1` | `P1` | **Validated** |
| `RT-04` | **CPU affinity** | Pin workloads to dedicated CPU cores. | `P1` | `P1` | **Validated** |
| `RT-05` | **Priority execution queues** | Prioritize latency-sensitive operations. | `P1` | `P1` | **Validated** |
| `RT-06` | **Deadline-aware scheduling** | Detect and handle missed execution deadlines. | `P1` | `P1` | **Validated** |
| `RT-07` | **Low-overhead event processing** | Process continuous streams of events. | `P1` | `P1` | **Not Implemented** |
| `RT-08` | **Shared-memory ring buffers** | Transfer data between components efficiently. | `P1` | `P1` | **Not Implemented** |
| `RT-09` | **Binary messaging** | Reduce serialization and parsing costs. | `P1` | `P1` | **Not Implemented** |
| `RT-10` | **High-precision timestamps** | Accurately measure and order events. | `P1` | `P1` | **Implemented** |
| `RT-11` | **Streaming interfaces** | Support continuous audio, financial and application data. | `P1` | `P1` | **Not Implemented** |
| `RT-12` | **Real-time resource reservation** | Reserve resources for latency-critical workloads. | `P2` | `P2` | **Not Implemented** |
| `RT-13` | **Lock-free data structures** | Reduce synchronization overhead where appropriate. | `P2` | `P2` | **Not Implemented** |
| `RT-14` | **Kernel-bypass networking** | Explore specialized ultra-low-latency networking. | `P2` | `P2` | **Not Implemented** |
| `RT-15` | **Latency observability** | Measure p50, p95, p99, p99.9 and p99.99 latency. | `P0` | `P0-Launch` | **Validated** |

## 9. Financial, Trading & HFT Infrastructure

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `FIN-01` | **Historical market replay** | Reproduce historical trading sessions. | `P1` | `P1` | **Partially Implemented** |
| `FIN-02` | **Parallel strategy backtesting** | Test thousands of trading strategies simultaneously. | `P1` | `P1` | **Not Implemented** |
| `FIN-03` | **Market-state snapshots** | Save and restore simulated market conditions. | `P1` | `P1` | **Validated** |
| `FIN-04` | **Counterfactual simulations** | Explore alternative market scenarios. | `P1` | `P1` | **Validated** |
| `FIN-05` | **Strategy isolation** | Execute customer-defined trading strategies securely. | `P1` | `P1` | **Validated** |
| `FIN-06` | **Risk calculation engine** | Run isolated financial risk models. | `P1` | `P1` | **Partially Implemented** |
| `FIN-07` | **Order-book simulation** | Reproduce market liquidity and order matching. | `P1` | `P1` | **Not Implemented** |
| `FIN-08` | **Event ordering** | Preserve the sequence of market events. | `P1` | `P1` | **Implemented** |
| `FIN-09` | **Fixed-point arithmetic** | Support precise monetary calculations. | `P1` | `P1` | **Partially Implemented** |
| `FIN-10` | **Market data adapters** | Connect to supported financial data feeds. | `P2` | `P2` | **Not Implemented** |
| `FIN-11` | **Trading execution adapters** | Connect strategies to approved execution systems. | `P2` | `P2` | **Not Implemented** |
| `FIN-12` | **Pre-trade risk controls** | Validate orders before submission. | `P2` | `P2` | **Not Implemented** |
| `FIN-13` | **Emergency kill switches** | Immediately stop faulty trading strategies. | `P2` | `P2` | **Implemented** |
| `FIN-14` | **Financial audit trails** | Record decisions, events and transactions. | `P1` | `P1` | **Validated** |
| `FIN-15` | **Ultra-low-latency execution** | Evaluate Wasmer for live HFT critical paths. | `P2` | `P2` | **Not Implemented** |

## 10. Security & Isolation

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `SEC-01` | **Memory isolation** | Prevent workloads from accessing each other's memory. | `P0` | `P0-Launch` | **Validated** |
| `SEC-02` | **Filesystem isolation** | Prevent unauthorized file access. | `P0` | `P0-Launch` | **Validated** |
| `SEC-03` | **Network isolation** | Restrict unauthorized network connections. | `P0` | `P0-Launch` | **Validated** |
| `SEC-04` | **CPU execution limits** | Stop runaway computations. | `P0` | `P0-Launch` | **Validated** |
| `SEC-05` | **Memory limits** | Prevent workloads from exhausting host memory. | `P0` | `P0-Launch` | **Validated** |
| `SEC-06` | **Execution interruption** | Terminate infinite loops and stalled workloads. | `P0` | `P0-Launch` | **Validated** |
| `SEC-07` | **Crash containment** | Prevent individual workload failures from crashing workers. | `P0` | `P0-Launch` | **Validated** |
| `SEC-08` | **Capability-based permissions** | Explicitly control what each environment can access. | `P0` | `P0-Launch` | **Validated** |
| `SEC-09` | **Secrets management** | Protect credentials and sensitive information. | `P1` | `P1` | **Validated** |
| `SEC-10` | **Private verifier isolation** | Prevent agents from accessing grading information. | `P0` | `P0-Launch` | **Validated** |
| `SEC-11` | **Cross-branch isolation** | Prevent branches from corrupting one another. | `P0` | `P0-Launch` | **Validated** |
| `SEC-12` | **Unprivileged execution** | Operate without root, privileged Docker or KVM. | `P0` | `P0-Launch` | **Validated** |
| `SEC-13` | **Tenant isolation** | Securely separate different customers. | `P1` | `P1` | **Not Implemented** |
| `SEC-14` | **Snapshot encryption** | Protect persisted environment state. | `P1` | `P1` | **Validated** |
| `SEC-15` | **Artifact signing** | Verify trusted runtime packages and snapshots. | `P1` | `P1` | **Not Implemented** |
| `SEC-16` | **Security auditing** | Independently assess runtime isolation and vulnerabilities. | `P0` | `P0-Scale` | **Partially Implemented** |
| `SEC-17` | **Egress controls** | Restrict external data transmission. | `P1` | `P1` | **Partially Implemented** |
| `SEC-18` | **Resource exhaustion protection** | Limit files, sockets, threads and other resources. | `P0` | `P0-Launch` | **Validated** |
| `SEC-19` | **Process-per-tenant + hardware MPK isolation** | Defend multi-tenant workers against Spectre/side-channel reads. | `P1` | `P1` | **Not Implemented** |
| `SEC-20` | **Prompt-injection DLP & DNS/egress firewall** | Block covert DNS/HTTP exfiltration of private workspace data. | `P1` | `P1` | **Not Implemented** |
| `SEC-21` | **Verifiable rollout receipts** | Signed cryptographic proofs of (module, seed, actions, fuel, reward). | `P2` | `P2` | **Not Implemented** |
| `SEC-22` | **Linux host outer jail (seccomp-bpf + Landlock)** | Wrap Wasmer host runner in an unprivileged Linux syscall jail. | `P0` | `P0-Scale` | **Not Implemented** |
| `SEC-23` | **SOC 2 / HIPAA / Zero-Data-Retention mode** | Ephemeral zeroed memory & compliance logging. | `P1` | `P1` | **Validated** |
| `SEC-24` | **Hardware attestation and confidential computing** | Prove to a customer which code is running, and keep their data encrypted in memory, using TDX, SEV-SNP or Arm CCA. | `P1` | `P1` | **Not Implemented** |
| `SEC-25` | **Desktop sandboxes for computer-use agents** | An agent drives a full graphical desktop inside a sandbox that can be forked and rewound. | `P1` | `P1` | **Not Implemented** |

## 11. Developer SDKs & APIs

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `SDK-01` | **Python SDK** | pip install wasmer-rl or unified Wasmer SDK. | `P0` | `P0-Launch` | **Validated** |
| `SDK-02` | **Rust SDK** | Native runtime integration. | `P0` | `P0-Launch` | **Validated** |
| `SDK-03` | **JavaScript SDK** | Agent and application integrations. | `P1` | `P1` | **Partially Implemented** |
| `SDK-04` | **Environment creation** | world.create() | `P0` | `P0-Launch` | **Validated** |
| `SDK-05` | **Execution** | world.exec() | `P0` | `P0-Launch` | **Validated** |
| `SDK-06` | **Environment stepping** | world.step() | `P0` | `P0-Launch` | **Validated** |
| `SDK-07` | **Batch execution** | pool.step_batch() | `P0` | `P0-Launch` | **Validated** |
| `SDK-08` | **Snapshot creation** | world.snapshot() | `P0` | `P0-Launch` | **Validated** |
| `SDK-09` | **Branching** | world.fork() | `P0` | `P0-Launch` | **Validated** |
| `SDK-10` | **Rewinding** | world.rewind() | `P0` | `P0-Launch` | **Validated** |
| `SDK-11` | **Reset** | world.reset() | `P0` | `P0-Launch` | **Validated** |
| `SDK-12` | **Persistence** | world.save() / world.restore() | `P1` | `P1` | **Validated** |
| `SDK-13` | **Suspend and resume** | world.suspend() / world.resume() | `P1` | `P1` | **Not Implemented** |
| `SDK-14` | **Event subscription** | world.subscribe() | `P1` | `P1` | **Not Implemented** |
| `SDK-15` | **Resource configuration** | CPU, RAM, permissions and execution limits. | `P0` | `P0-Launch` | **Validated** |
| `SDK-16` | **REST/gRPC APIs** | Remote execution and environment management. | `P1` | `P1` | **Not Implemented** |
| `SDK-17` | **CLI** | Create, execute, inspect and benchmark environments. | `P0` | `P0-Launch` | **Validated** |
| `SDK-18` | **Debugging tools** | Inspect snapshots, trajectories and execution failures. | `P1` | `P1` | **Validated** |

## 12. Ecosystem Integrations

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `INT-01` | **SandboxFusion** | RLVR and code verification. | `P0` | `P0-Launch` | **Validated** |
| `INT-02` | **Pydantic Monty** | Python code-mode agents. | `P0` | `P0-Launch` | **Validated** |
| `INT-03` | **veRL** | Large-scale RL post-training. | `P0` | `P0-Launch` | **Validated** |
| `INT-04` | **Hugging Face TRL** | PPO and GRPO training. | `P0` | `P0-Launch` | **Validated** |
| `INT-05` | **OpenEnv** | Stateful RL environments. | `P0` | `P0-Launch` | **Validated** |
| `INT-06` | **Prime Verifiers** | Reward verification and RL environments. | `P0` | `P0-Launch` | **Validated** |
| `INT-07` | **Gymnasium** | Standard RL environment interfaces. | `P0` | `P0-Launch` | **Validated** |
| `INT-08` | **SkyRL** | Distributed RL training. | `P1` | `P1` | **Not Implemented** |
| `INT-09` | **OpenRLHF** | RLHF infrastructure. | `P1` | `P1` | **Not Implemented** |
| `INT-10` | **NVIDIA NeMo Gym** | RL environment infrastructure. | `P1` | `P1` | **Not Implemented** |
| `INT-11` | **Tinker** | Model post-training ecosystem. | `P1` | `P1` | **Not Implemented** |
| `INT-12` | **FastMCP** | Agent code execution. | `P1` | `P0-Launch` | **Validated** |
| `INT-13` | **Pydantic AI** | Production AI agents. | `P1` | `P1` | **Not Implemented** |
| `INT-14` | **LangGraph** | Long-horizon agent workflows. | `P1` | `P1` | **Not Implemented** |
| `INT-15` | **Dify** | Agent and workflow execution. | `P1` | `P1` | **Not Implemented** |
| `INT-16` | **E2B-compatible API** | Existing sandbox customers. | `P2` | `P2` | **Not Implemented** |
| `INT-17` | **Ray** | Distributed execution. | `P1` | `P1` | **Not Implemented** |
| `INT-18` | **OpenTelemetry** | Enterprise observability. | `P1` | `P1` | **Not Implemented** |

## 13. Production Infrastructure & Commercialization

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `INF-01` | **Kubernetes deployment** | Restricted, unprivileged execution. | `P0` | `P0-Launch` | **Partially Implemented** |
| `INF-02` | **Slurm deployment** | Execution inside AI training clusters. | `P0` | `P0-Launch` | **Validated** |
| `INF-03` | **Enterprise BYOC** | Deploy Wasmer inside customer infrastructure. | `P0` | `P0-Launch` | **Not Implemented** |
| `INF-04` | **Air-gapped deployment** | Operate without public internet access. | `P1` | `P1` | **Validated** |
| `INF-05` | **Private Registry** | Distribute private applications and runtime images. | `P1` | `P1` | **Not Implemented** |
| `INF-06` | **Worker supervisor** | Manage execution workers and recovery. | `P1` | `P1` | **Not Implemented** |
| `INF-07` | **Managed Execution Cloud** | Fully hosted execution infrastructure. | `P1` | `P1` | **Not Implemented** |
| `INF-08` | **Persistent storage** | Store snapshots, logs and artifacts. | `P1` | `P1` | **Not Implemented** |
| `INF-09` | **Monitoring** | CPU, memory, latency and failure metrics. | `P0` | `P0-Scale` | **Validated** |
| `INF-10` | **Distributed tracing** | Trace requests across environments and workers. | `P1` | `P1` | **Partially Implemented** |
| `INF-11` | **Usage metering** | Measure execution, storage and resource consumption. | `P1` | `P1` | **Not Implemented** |
| `INF-12` | **Billing** | Support usage-based and enterprise pricing. | `P1` | `P1` | **Not Implemented** |
| `INF-13` | **Enterprise access controls** | RBAC, SSO and organizational permissions. | `P1` | `P1` | **Not Implemented** |
| `INF-14` | **Audit logging** | Record administrative and execution activity. | `P1` | `P1` | **Not Implemented** |
| `INF-15` | **Rolling upgrades** | Upgrade workers without unnecessary workload loss. | `P1` | `P1` | **Not Implemented** |
| `INF-16` | **Disaster recovery** | Recover from infrastructure failures. | `P1` | `P1` | **Not Implemented** |
| `INF-17` | **Customer parity harness** | Validate complete workload migration. | `P0` | `P0-Launch` | **Validated** |
| `INF-18` | **OEM runtime licensing** | Distribute Wasmer through cloud providers. | `P2` | `P2` | **Not Implemented** |

## 14. Unified Control Plane

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `CTL-01` | **Single world resource model** | One object, the world, with one lifecycle (create, run, fork, checkpoint, hibernate, migrate, delete) that every market uses. | `P0` | `P0-Launch` | **Not Implemented** |
| `CTL-02` | **One control API schema** | One versioned API definition for every operation. REST/gRPC (SDK-16), the CLI and all SDKs are generated from it. | `P0` | `P0-Launch` | **Not Implemented** |
| `CTL-03` | **One scheduler and placement engine** | One scheduler places every world on cores, machines and GPUs using priority, deadline, locality and cost. | `P0` | `P0-Launch` | **Not Implemented** |
| `CTL-04` | **One metadata and state store** | One consistent store for world records, checkpoint indexes, leases and ownership. | `P0` | `P0-Launch` | **Not Implemented** |
| `CTL-05` | **Declarative world manifest** | One file describes a world: image, limits, permissions, storage, triggers and GPU needs. | `P1` | `P1` | **Not Implemented** |
| `CTL-06` | **One policy engine** | Permissions, quotas, egress rules and budgets are decided in one place and enforced everywhere. | `P0` | `P0-Launch` | **Not Implemented** |
| `CTL-07` | **Namespaces and ownership** | Organization, project and world names with clear ownership, used by isolation, access control, metering and billing. | `P1` | `P1` | **Not Implemented** |
| `CTL-08` | **One binary with build profiles** | The same code base builds laptop, server, edge and embedded profiles that include only the subsystems each needs. | `P1` | `P1` | **Not Implemented** |

## 15. Plugin & Host Interface Layer

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `PLG-01` | **WebAssembly Component Model** | Run components and link them through typed interfaces. | `P1` | `P1` | **Not Implemented** |
| `PLG-02` | **Typed host interface definitions** | Every host capability is declared once in an interface language, and guest and host bindings are generated from it. | `P1` | `P1` | **Not Implemented** |
| `PLG-03` | **Host extension points** | A host application declares hooks, and customer code implements them inside a sandbox. | `P0` | `P0-Launch` | **Partially Implemented** |
| `PLG-04` | **Embedding SDKs for more host languages** | Embed the runtime from Go, Java, .NET, Node, Swift and Kotlin, not only Python and Rust. | `P1` | `P1` | **Partially Implemented** |
| `PLG-05` | **Plugin versioning and staged rollout** | Ship a new plugin version to some tenants first, compare, and roll back in one step. | `P1` | `P1` | **Not Implemented** |

## 16. GPU, Graphics & Device Interface

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `GPU-01` | **WebGPU for guests** | Guest programs use the GPU for compute and rendering through the standard WebGPU interface. | `P1` | `P1` | **Partially Implemented** |
| `GPU-02` | **Neural-network inference interface** | Guests load a model and run inference through one interface with host CPU, GPU and NPU backends. | `P1` | `P1` | **Not Implemented** |
| `GPU-03` | **GPU sharing and isolation** | Several tenants share a GPU with memory limits, time slices and no data leaking between them. | `P0` | `P0-Launch` | **Not Implemented** |
| `GPU-04` | **Shared model weights** | Model weights are mapped once, read-only, and shared by every world that uses them. | `P1` | `P1` | **Not Implemented** |
| `GPU-05` | **GPU state in checkpoints** | A checkpoint either saves GPU state or records how to rebuild it, so fork and restore work for GPU programs. | `P1` | `P1` | **Not Implemented** |
| `GPU-06` | **Distributed inference scheduling** | Route and batch inference requests across GPUs and machines. | `P1` | `P1` | **Not Implemented** |
| `GPU-07` | **Same GPU program in the browser** | The same guest binary uses WebGPU in a browser and on a server. | `P2` | `P2` | **Partially Implemented** |
| `GPU-08` | **Windows, input, audio and video** | Guests open windows, read keyboard, mouse and gamepad input, and play and decode audio and video. | `P2` | `P2` | **Partially Implemented** |
| `GPU-09` | **GPU training from guests** | A guest runs training and fine-tuning steps on host GPUs. | `P1` | `P1` | **Not Implemented** |
| `GPU-10` | **Training data loader path** | Stream dataset shards from storage to the GPU without extra copies. | `P1` | `P1` | **Not Implemented** |
| `GPU-11` | **Training job checkpoint and resume** | Stop a training job and resume it on another machine with the same result. | `P1` | `P1` | **Not Implemented** |

## 17. Durable Events, Queues & Streams

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `EVT-01` | **Durable timers and sleep** | Code can wait for minutes or months and resume at the right time after any restart. | `P0` | `P0-Launch` | **Not Implemented** |
| `EVT-02` | **Durable queues** | Messages between worlds survive crashes and are delivered at least once, with duplicates removed. | `P0` | `P0-Launch` | **Not Implemented** |
| `EVT-03` | **Durable ordered streams** | An append-only log with ordered replay and a saved position per consumer. | `P1` | `P1` | **Not Implemented** |
| `EVT-04` | **Replicated journal** | Events and state survive the loss of a machine because they are written to more than one. | `P0` | `P0-Launch` | **Not Implemented** |
| `EVT-05` | **Durable waits on outside events** | Code waits for a person, a webhook or another world, and the wait survives restarts. | `P1` | `P1` | **Not Implemented** |
| `EVT-06` | **State change and message in one step** | A world's state update and the messages it sends or consumes commit together or not at all. | `P1` | `P1` | **Not Implemented** |
| `EVT-07` | **Signals and queries** | Send a message to a running world, or read its state, without stopping it. | `P1` | `P1` | **Not Implemented** |

## 18. AI App Generator & Preview-to-Edge Infrastructure (Track B)

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `APP-01` | **<50 ms InstaBoot wake-from-sleep previews** | Wake sleeping Python/Node/PHP AI-generated preview apps in <50 ms. | `P0` | `P0-Scale` | **Not Implemented** |
| `APP-02` | **Browser-to-Edge seamless promotion** | Preview in browser Wasm and publish identical WASIX app to Edge in <1s. | `P1` | `P1` | **Partially Implemented** |
| `APP-03` | **In-sandbox HMR & file-watcher dev loop** | Fast hot-reload inside OverlayFs as AI coding agents stream file edits. | `P0` | `P0-Scale` | **Not Implemented** |
| `APP-04` | **Coupled App + Database undo/branching** | Rewind both code files and SQLite/embedded DB together on prompt undo. | `P0` | `P0-Launch` | **Validated** |
| `APP-05` | **White-label multi-tenant preview routing & TLS** | Custom wildcard preview domains, iframe auth, and rate limits. | `P0` | `P0-Scale` | **Not Implemented** |
| `APP-06` | **Turnkey WordPress / PHP / Laravel WASIX builder stack** | 1-second PHP + SQLite/MySQL preview-to-live stack. | `P1` | `P1` | **Not Implemented** |
| `APP-07` | **Builder OEM billing & revenue-share API** | Per-generated-app usage metering for white-label AI app platforms. | `P1` | `P1` | **Not Implemented** |

## 19. AI Browsers, Crawlers & Web-Agent Infrastructure (Track C)

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `WEB-01` | **High-density Wasm HTML/DOM-to-Markdown & A11y parser** | Extract clean Markdown/JSON at 10k+ pages/s/node without booting Chrome. | `P1` | `P1` | **Not Implemented** |
| `WEB-02` | **Coupled Headless Browser + Wasmer Agent CoW Controller** | Snapshot cookies, localStorage, and Wasm agent state together. | `P1` | `P1` | **Not Implemented** |
| `WEB-03` | **Per-sandbox residential proxy & cookie-jar isolation** | Route crawler sandboxes through isolated proxy tunnels. | `P1` | `P1` | **Not Implemented** |
| `WEB-04` | **Deterministic Web Time-Machine HTTP/DOM cassettes** | Record live websites into branchable deterministic Wasm worlds for Web-Agent RL. | `P1` | `P1` | **Not Implemented** |
| `WEB-05` | **JavaScript and DOM execution in the sandbox** | Run a page's scripts and build its DOM inside a world, so pages can be forked and replayed. | `P1` | `P1` | **Not Implemented** |
| `WEB-06` | **In-page agent and extension sandbox** | Run agent code inside a real browser tab with limited permissions. | `P2` | `P2` | **Not Implemented** |

## 20. GPU Inference Bridge & Hardware Acceleration

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `ACC-01` | **High-throughput vLLM / SGLang continuous-batching bridge** | Multiplex 30k+ paused CPU worlds into GPU inference servers. | `P0` | `P0-Scale` | **Not Implemented** |
| `ACC-02` | **Host-accelerated tensor/ONNX/embedding callouts** | Allow environments/verifiers to invoke host AMX/GPU embedding or judge models. | `P1` | `P1` | **Not Implemented** |
| `ACC-03` | **Co-located GPU-node CPU governor (wasmer-rolloutd)** | Isolate spare CPU cores/RAM on 8xH100 nodes without starving NCCL/GPU drivers. | `P0` | `P0-Scale` | **Not Implemented** |
| `ACC-04` | **ARM64 NEON / Apple AMX & x86 AVX-512 SIMD pass-through** | Maximize vector throughput for NumPy, DuckDB, and physics engines. | `P1` | `P1` | **Partially Implemented** |
| `ACC-05` | **RDMA / NVMe-oF fast remote checkpoint streaming** | Stream compressed checkpoints across multi-rack training clusters. | `P2` | `P2` | **Not Implemented** |

## 21. Workflow Execution (layer over sections 7, 14 and 17)

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `WFL-01` | **Workflows as ordinary code** | A workflow is normal code whose steps are durable, with no separate language. | `P1` | `P1` | **Not Implemented** |
| `WFL-02` | **Declarative workflow definitions** | Workflows written as a graph in YAML or JSON run on the same runtime as code workflows. | `P2` | `P2` | **Not Implemented** |
| `WFL-03` | **Retry, timeout and backoff policy** | Each step declares how it retries and when it gives up. | `P1` | `P1` | **Not Implemented** |
| `WFL-04` | **Workflow versions side by side** | Old runs finish on the old version while new runs start on the new one. | `P1` | `P1` | **Not Implemented** |
| `WFL-05` | **Child workflows and fan-out** | A workflow starts many children, waits for them, and combines the results. | `P1` | `P1` | **Not Implemented** |
| `WFL-06` | **Run search and inspection** | List, search and inspect every run and its step history. | `P1` | `P1` | **Not Implemented** |
| `WFL-07` | **Connector library** | Ready-made steps for HTTP, databases, queues and common SaaS products. | `P2` | `P2` | **Not Implemented** |
| `WFL-08` | **Migration adapters** | Run existing Temporal, Step Functions or Airflow definitions with small changes. | `P2` | `P2` | **Not Implemented** |

## 22. Real-Time Data Processing (layer over sections 5, 8 and 17)

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `STR-01` | **Stream source and sink connectors** | Read from and write to Kafka, Kinesis, Pulsar and NATS. | `P1` | `P1` | **Not Implemented** |
| `STR-02` | **Windowed keyed state** | Per-key state with time windows, saved by checkpoints. | `P1` | `P1` | **Not Implemented** |
| `STR-03` | **Event time and watermarks** | Handle late and out-of-order events correctly. | `P1` | `P1` | **Not Implemented** |
| `STR-04` | **Exactly-once stream processing** | Each event changes state once, even across crashes. | `P1` | `P1` | **Not Implemented** |
| `STR-05` | **Sandboxed functions inside data engines** | Run user functions inside DuckDB, Postgres, Flink or Spark at near-native speed. | `P1` | `P1` | **Not Implemented** |
| `STR-06` | **Change-data-capture ingestion** | Follow a database's change log as a stream. | `P2` | `P2` | **Not Implemented** |

## 23. Synthetic Data Generation & Verification (layer over sections 4, 5 and 6)

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `SYN-01` | **Generation pipeline** | Fan a generator out across many worlds and collect the samples. | `P1` | `P1` | **Not Implemented** |
| `SYN-02` | **Verifier plug-ins with accept and reject records** | Each sample is run through checks (tests, proofs, executions) and the result is recorded. | `P0` | `P0-Launch` | **Not Implemented** |
| `SYN-03` | **Dataset export** | Write accepted samples as Parquet, JSONL or Hugging Face datasets. | `P1` | `P1` | **Not Implemented** |
| `SYN-04` | **Provenance per sample** | Every sample records its generator, seed, model, verifier and world fingerprint. | `P1` | `P1` | **Not Implemented** |
| `SYN-05` | **Duplicate and diversity scoring** | Remove near-duplicates and measure how varied the dataset is. | `P2` | `P2` | **Not Implemented** |
| `SYN-06` | **Quality scoring with judge models** | Score samples with judge or embedding models and filter by score. | `P1` | `P1` | **Not Implemented** |
| `SYN-07` | **Personal data and licence filters** | Detect and remove personal data and licensed content before export. | `P1` | `P1` | **Not Implemented** |

## 24. Embedded Systems & Local AI

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `EMB-01` | **Small-footprint runtime build** | A runtime build small enough for phones, gateways and appliances, with a stated size and memory budget. | `P1` | `P1` | **Not Implemented** |
| `EMB-02` | **Interpreter tier for platforms that forbid JIT** | Run on iOS, consoles and locked-down devices where generating code at run time is not allowed. | `P1` | `P1` | **Not Implemented** |
| `EMB-03` | **Microcontroller and RTOS targets** | Ahead-of-time compiled modules for Cortex-M and RISC-V under Zephyr or FreeRTOS. | `P2` | `P2` | **Not Implemented** |
| `EMB-04` | **Fixed memory budget** | Run with a hard memory ceiling and no allocation after start. | `P1` | `P1` | **Not Implemented** |
| `EMB-05` | **Signed over-the-air updates with rollback** | Update modules in the field, verify the signature, and roll back if the new one fails. | `P1` | `P1` | **Not Implemented** |
| `EMB-06` | **Offline operation and sync** | Work with no network and reconcile state when it returns. | `P2` | `P2` | **Not Implemented** |
| `EMB-07` | **On-device model inference** | Run models on the device's own CPU, GPU or NPU. | `P1` | `P1` | **Not Implemented** |
| `EMB-08` | **Mobile app embedding** | Ship the runtime inside iOS and Android apps. | `P1` | `P1` | **Partially Implemented** |
| `EMB-09` | **Hardware input and output** | Guests reach GPIO, I2C, SPI, serial ports and sensors through permissioned interfaces. | `P2` | `P2` | **Not Implemented** |
| `EMB-10` | **Power-aware scheduling** | Batch work and sleep cores to meet a power budget. | `P2` | `P2` | **Not Implemented** |

## 25. Gaming & Interactive Execution

| ID | Capability | Requirement | Priority | Tier | Current Status |
| --- | --- | --- | --- | --- | --- |
| `GAM-01` | **Frame-paced execution** | Game code runs inside a fixed frame budget with no compile or reclaim pauses. | `P2` | `P2` | **Not Implemented** |
| `GAM-02` | **Console and mobile targets** | Run on consoles and phones, where code generation at run time is restricted. | `P2` | `P2` | **Not Implemented** |
| `GAM-03` | **Sandboxed mods and user content** | Players' code runs with limits and cannot harm the game or other players. | `P2` | `P2` | **Not Implemented** |
| `GAM-04` | **Rollback netcode from snapshots** | Rewind and replay game state within a frame for network play. | `P2` | `P2` | **Not Implemented** |
| `GAM-05` | **Hot reload that keeps state** | Change game code while it runs without losing the session. | `P2` | `P2` | **Not Implemented** |
| `GAM-06` | **Asset streaming** | Map and stream large assets without loading them fully. | `P2` | `P2` | **Not Implemented** |
| `GAM-07` | **Identical simulation on every platform** | The same inputs give the same game state on every CPU and operating system. | `P2` | `P2` | **Not Implemented** |
| `GAM-08` | **Game engine integrations** | Use the runtime from Unreal, Unity and Godot. | `P2` | `P2` | **Not Implemented** |

## Benchmark & Validation Suites

| ID | Benchmark | What It Proves | Competitors | Status | Path |
| --- | --- | --- | --- | --- | --- |
| `BENCH-01` | **Forge-1M** | 1,000,000 live compiled 3D robotics sandboxes in <9.4 GiB RAM & deterministic SIMD RL | Wasmer 7, Singlepass, Native C, Docker | **Validated** | `benchmarks/forge-1m/` |
| `BENCH-02` | **Python Time Machine** | 4,096 resident CPython worlds, restored SQLite transactions and 1,000 active turns (INF-09a) | Native Python os.fork, pickle/deepcopy, Monty 1.7, Pyodide | **Validated** | `benchmarks/omniworld/` |
| `BENCH-03` | **ChronoLab (OmniWorld V2)** | Unmodified WASIX Python + NumPy, pandas, and online scikit-learn branching across 12+ recursive levels | Native Python, Docker, Pyodide | **Partially Implemented** | `benchmarks/omniworld/Wasmer-8-OmniWorld-v2-Frontier-Design.md` |
| `BENCH-04` | **RLVR Bench** | 4,096 parallel tasks in 305 ms, 0.0% busy-server score flips, 25/25 reward hacks blocked | Pydantic Monty 1.7, Server Pyodide, Subprocesses, SandboxFusion | **Validated** | `benchmarks/rl-bench/` |
| `BENCH-05` | **RL Training Bench** | 5-seed controlled 2x2 PPO AND real Qwen2.5-0.5B CPU LoRA GRPO convergence & OOD generalization | Native Python Pool, Native os.fork, Stateless Replay | **Partially Implemented** | `benchmarks/omniworld/` |
| `BENCH-06` | **Tree-RL Bench** | Multi-level recursive branching (Depth 8-16), dead-group rewind rescue, and learning efficiency | Native os.fork branching, Turn-0 replay execution | **Partially Implemented** | `benchmarks/omniworld/` |
| `BENCH-07` | **Agent Marathon** | Persistent agents running 24-72 hours with scale-to-zero hibernation and crash recovery | Process-based agents, durable execution platforms | **Not Implemented** | `benchmarks/` |
| `BENCH-08` | **Agent Swarm Bench** | 1,024-16,384 cooperating agents communicating over in-memory wlk-vnet-switch | Native worker pools, Docker Compose networks | **Not Implemented** | `benchmarks/` |
| `BENCH-09` | **Durable Execution Bench** | Checkpointing, HTTP cassette idempotency, and crash recovery without duplicate external effects | Temporal, Restate, DBOS | **Not Implemented** | `benchmarks/` |
| `BENCH-10` | **Market Replay Bench** | 1,000+ parallel isolated financial strategies & counterfactual market shock branches | Native Python, C++, Rust | **Not Implemented** | `benchmarks/` |
| `BENCH-11` | **Real-Time Bench** | Predictable p50/p99/p99.99 tail latency under sustained 95%+ load | Native Rust/C++, Wasmtime | **Not Implemented** | `benchmarks/` |
| `BENCH-12` | **Restricted Cluster Bench** | Zero-root execution inside non-root OS lockdowns, Slurm Apptainer, and K8s restricted pods | nsjail, Docker, Firecracker | **Partially Implemented** | `benchmarks/rl-bench/bench4_locked_servers_and_crashes.py` |
| `BENCH-13` | **Security Bench** | Memory/FS/network isolation, OOM/loop containment, and 40-attack anti-reward-hacking resistance | Monty, Subprocesses, Docker, gVisor | **Validated** | `benchmarks/rl-bench/bench3_stability_and_cheating.py` |
| `BENCH-14` | **Production Soak Bench** | Multi-hour 500k+ branch/rewind soak under 20% fault storm with ~0.00 MB RSS drift | Compatible competing runtimes | **Not Implemented** | `benchmarks/` |
| `BENCH-15` | **O(T^2) Replay Cliff Bench** | O(1) (<50 us) mid-episode branching at Turn 4..64 after heavy pandas/sklearn setup vs O(T^2) replay | SandboxFusion, Docker, stateless cloud sandboxes | **Not Implemented** | `benchmarks/` |
| `BENCH-16` | **8xH100 End-to-End Cluster TCO Bench** | Dollar cost per 1M episodes & GPU stall reduction on Qwen2.5-7B + vLLM + veRL GRPO | veRL + Docker/SandboxFusion, Modal, E2B, Prime Sandboxes | **Not Implemented** | `benchmarks/` |
| `BENCH-17` | **InstaBoot App-Preview Wake Race (Track B)** | <50 ms full-stack Python/PHP wake-from-sleep + coupled App+DB prompt undo | Docker/Cloud Run, Fly.io, WebContainers, Blaxel | **Not Implemented** | `benchmarks/` |
| `BENCH-18` | **Web Time-Machine Bench (Track C)** | Deterministic branchable multi-turn Web-Agent RL over recorded HTTP/DOM cassettes | Live headless browser pools | **Not Implemented** | `benchmarks/` |
| `BENCH-19` | **Control Plane Bench** | World create, place, hibernate and migrate rates and tail latency through the one control API | Kubernetes, Nomad, Fly Machines, Firecracker fleet managers | **Not Implemented** | `benchmarks/control-plane/` |
| `BENCH-20` | **Workflow & Durable Events Bench** | Durable step, timer and queue throughput, recovery time and duplicate rate | Temporal, Restate, DBOS, AWS Step Functions, Inngest | **Not Implemented** | `benchmarks/workflows/` |
| `BENCH-21` | **Stream Processing Bench** | Events per second, end-to-end latency and exactly-once recovery with sandboxed functions | Flink, Kafka Streams, Arroyo, RisingWave | **Not Implemented** | `benchmarks/streams/` |
| `BENCH-22` | **GPU & Inference Bench** | Guest WebGPU and inference overhead against native, and tenants per GPU | Native wgpu/Dawn, ONNX Runtime, llama.cpp, WasmEdge wasi-nn | **Not Implemented** | `benchmarks/gpu/` |
| `BENCH-23` | **Embedded Footprint Bench** | Binary size, memory floor, start time and speed on phone-class and microcontroller-class hardware | WAMR, wasm3, wasmi, Wasmtime (Pulley) | **Not Implemented** | `benchmarks/embedded/` |
| `BENCH-24` | **Frame Pacing & Rollback Bench** | Frame-time p99 and p99.9, and rollback cost per frame, for sandboxed game code | Native C++, Lua/LuaJIT, C# (Unity), Wasmtime | **Not Implemented** | `benchmarks/gaming/` |
