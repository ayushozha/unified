# Repository-Level 5-Status Gap Analysis (`vendor/wasmer-engine` + `vendor/wasmer-next`)

**Audited Baseline:** `wasmer-engine 17118add9a` + `wasmer-next c460f4a6c5` · **Updated:** `2026-12-30T09:19:52Z`

## 1. Executive Summary by Status

| Status | Count | Share | Meaning |
| --- | ---: | ---: | --- |
| **Validated** | `148` | `42.3%` | Implemented AND verified with reproducible measured benchmarks/parity tests in `benchmarks/` or `records/`. |
| **Implemented** | `21` | `6.0%` | Present in `vendor/wasmer-engine` or `vendor/wasmer-next`, needs integration/benchmark validation. |
| **Needs Fixing** | `0` | `0.0%` | Exists but hits a confirmed performance, scaling, or correctness bug documented in `blast-radius-and-edge-cases.md`. |
| **Partially Implemented** | `35` | `10.0%` | Foundation exists (e.g., macOS-only or prototype-only), missing production cross-platform or dynamic-linking pieces. |
| **Not Implemented** | `146` | `41.7%` | Clean-sheet engineering required via upcoming atomic sub-feature PRs. |
| **TOTAL** | **`350`** | `100.0%` | Complete unified roadmap (zero features cut). |

## 2. Breakdown by Subsystem Section

| Section | Total | Validated | Implemented | Needs Fixing | Partial | Not Impl |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1. Core Execution Engine | **22** | 16 | 3 | 0 | 2 | 1 |
| 2. Checkpointing & Time-Travel Engine | **26** | 23 | 0 | 0 | 2 | 1 |
| 3. Language & Library Compatibility | **25** | 13 | 0 | 0 | 6 | 6 |
| 4. Deterministic Execution & Virtual Environment | **12** | 10 | 0 | 0 | 2 | 0 |
| 5. Parallel & Distributed Execution | **15** | 8 | 1 | 0 | 0 | 6 |
| 6. Reinforcement Learning Infrastructure | **28** | 20 | 5 | 0 | 2 | 1 |
| 7. Long-Horizon Agent Infrastructure | **25** | 5 | 3 | 0 | 4 | 13 |
| 8. Real-Time Execution Infrastructure | **15** | 7 | 1 | 0 | 0 | 7 |
| 9. Financial, Trading & HFT Infrastructure | **15** | 4 | 2 | 0 | 3 | 6 |
| 10. Security & Isolation | **25** | 15 | 3 | 0 | 2 | 5 |
| 11. Developer SDKs & APIs | **18** | 14 | 0 | 0 | 1 | 3 |
| 12. Ecosystem Integrations | **18** | 8 | 0 | 0 | 0 | 10 |
| 13. Production Infrastructure & Commercialization | **18** | 4 | 0 | 0 | 2 | 12 |
| 14. Unified Control Plane | **8** | 0 | 1 | 0 | 1 | 6 |
| 15. Plugin & Host Interface Layer | **5** | 0 | 0 | 0 | 2 | 3 |
| 16. GPU, Graphics & Device Interface | **11** | 0 | 0 | 0 | 3 | 8 |
| 17. Durable Events, Queues & Streams | **7** | 0 | 0 | 0 | 0 | 7 |
| 18. AI App Generator & Preview-to-Edge Infrastructure (Track B) | **7** | 1 | 0 | 0 | 1 | 5 |
| 19. AI Browsers, Crawlers & Web-Agent Infrastructure (Track C) | **6** | 0 | 0 | 0 | 0 | 6 |
| 20. GPU Inference Bridge & Hardware Acceleration | **5** | 0 | 2 | 0 | 1 | 2 |
| 21. Workflow Execution (layer over sections 7, 14 and 17) | **8** | 0 | 0 | 0 | 0 | 8 |
| 22. Real-Time Data Processing (layer over sections 5, 8 and 17) | **6** | 0 | 0 | 0 | 0 | 6 |
| 23. Synthetic Data Generation & Verification (layer over sections 4, 5 and 6) | **7** | 0 | 0 | 0 | 0 | 7 |
| 24. Embedded Systems & Local AI | **10** | 0 | 0 | 0 | 1 | 9 |
| 25. Gaming & Interactive Execution | **8** | 0 | 0 | 0 | 0 | 8 |

## 3. Line-by-Line Repository Evidence & Remaining Gap Register

### 1. Core Execution Engine

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `ENG-01` | Dynamic memory allocation | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/vm/src/memory.rs`, `benchmarks/forge-1m/results/verification_summary.json` | Auto-select Dynamic style by default in C/Python SDKs for bounded <=64 MiB modules. |
| `ENG-02` | Lightweight instances | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/vm/src/cow_memory.rs`, `vendor/wasmer-engine/lib/vm/src/instance/allocator.rs`, `vendor/wasmer-engine/lib/compiler/src/engine/tunables.rs` |  |
| `ENG-03` | Shared runtime memory | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/wasix/exec/src/base.rs`, `benchmarks/omniworld/engine/src/py_vm.rs`, `benchmarks/omniworld/results/wasmer8_omniworld_results.json` | Unify macOS Mach CoW and Linux sealed memfd under one Engine Tunable. |
| `ENG-04` | Hardware Copy-on-Write | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `vendor/wasmer-next/lib/wasix/exec/src/base.rs`, `vendor/wasmer-engine/lib/vm/src/cow_memory.rs` | The hardware-backed Linux path uses sealed memfd views. It does not require userfaultfd. CHK-12 still needs a full Python rewind under 30 µs on physical Linux hosts. |
| `ENG-05` | Fast initialization | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/compiler/src/engine/artifact.rs`, `bench1_batch_stragglers.json (0.12 ms median)`, `OmniWorld Stage 1 (8.33 ms CPython Mach-O load)` | Add pre-frozen Wizer disk snapshots (ENG-08) for <3 ms cold Python CLI startup. |
| `ENG-06` | Compiler optimization | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/cli/Cargo.toml`, `vendor/wasmer-next/lib/cli/src/backend.rs`, `vendor/wasmer-engine/lib/engine/src/backend/mod.rs` |  ENG-06e is a local experiment. Check compiler tiers and native Linux performance before promotion. Six tiny labels improved. The 16 to 1024 function sweep showed no clear default gain. The zero-frame division trap also reproduced on unchanged main. ENG-06g is a local experiment. Check compiler tiers and native Linux performance before promotion. Keep the 19-input memory increase visible. The median sampled process peak rose by 2.28 MiB of footprint and 2.34 MiB of resident memory. |
| `ENG-07` | Precompiled artifacts | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/compiler/src/engine/artifact.rs`, `PR #196 (17118add9a): 8.33 ms warm deserialize_from_file` | Wrap in multi-process content-addressed disk cache (ENG-20). |
| `ENG-08` | Pre-initialized runtime images | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/world_checkpoint.rs`, `vendor/wasmer-engine/lib/engine/src/entities/world_slot.rs`, `vendor/wasmer-engine/lib/vm/src/cow_memory.rs` |  |
| `ENG-09` | Dynamic linking | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/wasix/exec/src/dynamic.rs`, `vendor/wasmer-next/lib/wasix/exec/src/abi.rs`, `vendor/wasmer-engine/lib/engine/src/entities/instance.rs` |  |
| `ENG-10` | Instance pooling | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `ThreadWorldPool (32,768 worlds across 16 warm executors)` | Package into reusable wasmer-rl Rust & Python SDK crate. |
| `ENG-11` | Multithreading | `P1` | **Implemented** | `vendor/wasmer-next/lib/wasix/exec/src/thread.rs`, `bench2 live threaded HTTP+SQLite web app (110.4 ms)` | Add barrier quiescence for multi-threaded CoW checkpointing (CHK-22). |
| `ENG-12` | SIMD optimization | `P1` | **Validated** | `vendor/wasmer-engine/lib/compiler-cranelift/`, `Forge-1M Cranelift 128-bit SIMD (159,908 eps/s, 33.7x over Singlepass)` | Benchmark NumPy/OpenBLAS WASIX SIMD kernels vs native BLAS. |
| `ENG-13` | Cross-platform execution | `P0-Launch` | **Implemented** | `vendor/wasmer-engine/lib/vm/`, `benchmarks/omniworld/engine/src/main.rs`, `benchmarks/omniworld/engine/src/process_memory.rs` | Run the full OmniWorld and RL validation suite on Linux x86-64 and ARM64, including full guest and learner execution. |
| `ENG-14` | Memory reclamation | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/vm/src/store.rs`, `vendor/wasmer-engine/lib/engine/src/entities/store/mod.rs`, `benchmarks/omniworld/engine/src/py_vm.rs` |  |
| `ENG-15` | Decoupled code/table sharing (World-Slot Multiplexing) | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/vm/src/cow_memory.rs`, `vendor/wasmer-engine/lib/engine/src/entities/world_slot.rs`, `vendor/wasmer-engine/lib/engine/src/entities/memory/mod.rs` |  |
| `ENG-16` | StoreObjects freelist & dynamic table budgets | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/vm/src/store.rs`, `vendor/wasmer-engine/lib/vm/src/instance/mod.rs`, `vendor/wasmer-engine/lib/compiler/src/constants.rs` |  |
| `ENG-17` | Deterministic instruction-fuel metering | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/compiler-cranelift/src/translator/code_translator.rs`, `vendor/wasmer-engine/lib/compiler-cranelift/src/translator/func_translator.rs`, `vendor/wasmer-engine/lib/compiler-cranelift/src/func_environ.rs` |  |
| `ENG-18` | Tiered compilation (Cranelift -> LLVM) | `P1` | **Not Implemented** | `vendor/wasmer-engine/lib/compiler-cranelift/`, `vendor/wasmer-engine/lib/compiler-llvm/` | Design background function hot-swap trampoline. |
| `ENG-19` | Zero-copy Host-Guest Arrow / DLPack buffers | `P0-Scale` | **Implemented** | `vendor/wasmer-engine/lib/vm/src/cow_memory/host_view.rs`, `vendor/wasmer-engine/lib/vm/src/cow_memory.rs`, `benchmarks/host-views/src/main.rs` | Not Validated. Default policy loses first full guest pass at 1 GiB to wasmtime warm-page memcpy (62.8 vs 41.5 ms; a second loop with identical settings measured 40.5 ms in the same run), ties at 64 MiB (2.386 vs 2.388 ms), and copies 1 MiB at 1 MiB like every competitor. Warm guest sum trails wasmtime at 64 MiB and 1 GiB under load, with views equal to plain guest pages. Darwin arm64 has no superpages or unprivileged wiring for this mapping. macOS arm64 only; no Python host binding, WASIX NumPy consumer or GPU DLPack. |
| `ENG-20` | Content-addressed multi-process artifact cache | `P0-Scale` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/artifact_cache_and_dag.rs`, `records/ENG-20/02-experiment-and-benchmark.json (99.62x faster 11-module load, 26.93 ms p50, 8/8 concurrent OS processes race-free)` | Wire ContentAddressedArtifactCache into wasmer-next CLI default cache root. |
| `ENG-21` | 64-bit WebAssembly (Memory64) | `P2` | **Partially Implemented** | `vendor/wasmer-engine/lib/types/src/features.rs` | Validate Memory64 codegen and WASIX pointer widths. |
| `ENG-22` | Isomorphic Browser + Server execution | `P1` | **Partially Implemented** | `vendor/wasmer-next/wlk/crates/vfs-web/`, `vendor/wasmer-next/wlk/crates/vnet-web/` | End-to-end browser-to-Edge live handoff benchmark. |

### 2. Checkpointing & Time-Travel Engine

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `CHK-01` | Complete memory snapshots | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `85.7 us CoW snapshot of 22 MiB CPython+SQLite` | Promote into vendor/wasmer-next/wlk/crates/checkpoint. |
| `CHK-02` | Internal mutable globals | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/vm/src/instance/mod.rs`, `vendor/wasmer-engine/lib/engine/src/entities/instance.rs`, `vendor/wasmer-engine/lib/engine/src/backend/sys/entities/instance.rs` | Wire into multi-instance dlopen checkpoint bundle in CHK-04. |
| `CHK-03` | Function table snapshots | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/vm/src/table.rs`, `vendor/wasmer-engine/lib/vm/src/store.rs`, `vendor/wasmer-engine/lib/engine/src/entities/table/mod.rs` | Wire into wasix-dylink multi-instance dlopen checkpoint bundle in CHK-04. |
| `CHK-04` | Multi-instance checkpointing | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/instance.rs`, `vendor/wasmer-engine/lib/vm/src/store.rs`, `vendor/wasmer-engine/lib/engine/tests/multi_instance_snapshot.rs` | Engine-level two-pass atomic InstanceGroupSnapshot (capture, restore, restore_and_unwind_extra) validated across unmodified CPython + real WASIX .so wheels; async Fiber stack + wlk-checkpoint coordinator integration tracked under CHK-01/ENG-09. |
| `CHK-05` | Filesystem snapshots | `P0-Launch` | **Validated** | `vendor/wasmer-next/wlk/crates/vfs-overlay/`, `benchmarks/omniworld/engine/src/py_vm.rs`, `OmniWorld CoW VFS hedges.json + audit.jsonl rewind` | Wire wlk-vfs-overlay snapshot handles into wlk-checkpoint. |
| `CHK-06` | File descriptor restoration | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/cow_vfs.rs`, `vendor/wasmer-engine/lib/engine/tests/cow_vfs_fd_quotas_and_diff.rs`, `benchmarks/omniworld/engine/src/py_vm.rs` |  |
| `CHK-07` | Instant reset | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `benchmarks/forge-1m/`, `31.6 us Python+SQLite reset; <1 us compiled reset` | Expose as world.reset() in unified SDK. |
| `CHK-08` | Environment branching | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `231,556 CoW Python+SQLite worlds/sec; 256-way branch in 63.2 us compiled` | Extend to unmodified dlopen numpy/pandas/sklearn packages. |
| `CHK-09` | Environment rewind | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `31.58 us p50 / 101.33 us p99 over 1,000 live SQLite+Python rewinds` | Port to Linux UFFDIO_WP / memfd (CHK-12). |
| `CHK-10` | Recursive branching | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `benchmarks/omniworld/engine/src/chronolab.rs`, `benchmarks/omniworld/engine/src/chronolab/branches.rs` |  |
| `CHK-11` | Dirty-page tracking | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/wasix/exec/src/pagemap.rs`, `vendor/wasmer-engine/lib/vm/src/cow_memory.rs`, `vendor/wasmer-engine/lib/vm/src/cow_memory/linux.rs` |  |
| `CHK-12` | Linux-native CoW | `P0-Launch` | **Partially Implemented** | `vendor/wasmer-next/lib/wasix/exec/src/base.rs`, `vendor/wasmer-next/lib/wasix/exec/src/memory_image.rs`, `vendor/wasmer-engine/lib/vm/src/cow_memory.rs` | Verify full Python instance creation and turn-boundary rewind under 30 µs on physical x86-64 and ARM64 Linux hosts. |
| `CHK-13` | Persistent checkpoints | `P1` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/world_checkpoint.rs`, `vendor/wasmer-engine/lib/engine/src/entities/world_slot.rs`, `vendor/wasmer-engine/lib/engine/tests/persistent_world_images.rs` |  |
| `CHK-14` | Incremental checkpoints | `P1` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/world_checkpoint.rs`, `vendor/wasmer-engine/lib/vm/src/cow_memory.rs`, `vendor/wasmer-engine/lib/engine/tests/persistent_world_images.rs` |  |
| `CHK-15` | Checkpoint compression | `P1` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/world_checkpoint.rs`, `vendor/wasmer-engine/lib/vm/src/cow_memory.rs`, `vendor/wasmer-engine/lib/engine/tests/persistent_world_images.rs` |  |
| `CHK-16` | Cross-machine restoration | `P1` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/artifact_cache_and_dag.rs`, `records/ENG-20/02-experiment-and-benchmark.json (PortableWorkerBundle 5/5 isolated Worker B OS processes restored in 123.06 ms p50 at 100% SHA-256 parity)` | Validate cross-host Linux x86_64 <-> Linux x86_64 cluster transfer over gRPC. |
| `CHK-17` | Network snapshots | `P1` | **Validated** | `vendor/wasmer-next/wlk/crates/vnet-switch/`, `vendor/wasmer-next/wlk/crates/vnet/src/queues.rs`, `benchmarks/wlk/namespace_queues.py` | In-flight TCP and UDP queues verified for guest and direct traffic on paused, fixed-topology switches. Reopening closed endpoints and cross-process migration are outside the queue contract. |
| `CHK-18` | Multi-environment snapshots | `P1` | **Validated** | `vendor/wasmer-next/wlk/crates/vnet-switch/`, `vendor/wasmer-next/wlk/crates/checkpoint/src/lib.rs`, `benchmarks/omniworld/engine/tests/fleet.rs` | Coordinated snapshots and restores verified for a fixed group of cooperating environments and one switch. Embedders supply isolated machine state and gate all activity. |
| `CHK-19` | Snapshot versioning | `P1` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/world_checkpoint.rs`, `vendor/wasmer-engine/lib/engine/tests/persistent_world_images.rs`, `PR #8 (ENG-08 / CHK-19): Self-identifying binary headers (WCHKIMG\0 / WCHKDLT\0, format_version=1, endianness, CPU arch, Engine::deterministic_id(), per-instance function/global schema signatures, compression-invariant 256-bit BLAKE3 Merkle world_state_digest, and pre-allocation BLAKE3 envelope MAC); verified across 25+ corruption, truncation, version, fuel/Singlepass engine-mismatch, and wrong-parent adversarial checks with 0 panics` |  |
| `CHK-20` | Mid-execution checkpointing | `P2` | **Partially Implemented** | `vendor/wasmer-next/lib/wasix/exec/src/asyncify.rs`, `vendor/wasmer-next/lib/wasix/exec/src/fork.rs`, `stack_save / stack_restore & asyncify unwind exist in wasix/exec` | Unify asyncify stack snapshots with CoW memory checkpoints. |
| `CHK-21` | File-backed SQLite / DuckDB WAL CoW safety | `P0-Scale` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/cow_vfs.rs`, `vendor/wasmer-engine/lib/engine/tests/cow_vfs_fd_quotas_and_diff.rs`, `benchmarks/omniworld/engine/src/py_vm.rs` |  |
| `CHK-22` | Multi-thread barrier quiescence | `P1` | **Not Implemented** | `vendor/wasmer-next/lib/wasix/exec/src/thread.rs` | Add cooperative safepoint barrier for spawned guest threads. |
| `CHK-23` | Content-addressed checkpoint DAG store | `P1` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/artifact_cache_and_dag.rs`, `records/ENG-20/02-experiment-and-benchmark.json (64-world 8-instance NumPy+sklearn+SQLite-WAL DAG in 32.53 MiB, 15.29x vs .wchk, 12.10 ms p50 commit, GC 49.4 ms)` | Optional remote S3/R2 object-store backend adapter. |
| `CHK-24` | Controlled post-fork entropy re-seeding | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `fork_world(snap, seed_mix) verified` | Expose explicit ForkEntropyPolicy enum in public SDK. |
| `CHK-25` | Time-travel state diff inspector | `P1` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/cow_vfs.rs`, `vendor/wasmer-engine/lib/engine/src/entities/world_slot.rs`, `vendor/wasmer-engine/lib/engine/tests/cow_vfs_fd_quotas_and_diff.rs` |  |
| `CHK-26` | Ephemeral token & socket scrubbing on restore | `P1` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/artifact_cache_and_dag.rs`, `vendor/wasmer-engine/lib/engine/src/entities/cow_vfs.rs`, `records/ENG-20/02-experiment-and-benchmark.json (RestoreSanitizePolicy purged 3 secret env vars, 2 secret VFS files incl. nlink==0 FD, and 2 socket FDs with 0 leaked bytes)` | Expose declarative sanitize rules in Python SDK. |

### 3. Language & Library Compatibility

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `LNG-01` | Python | `P0-Launch` | **Validated** | `benchmarks/omniworld/`, `benchmarks/rl-bench/`, `CPython 3.13.15 (1,818 stdlib files) validated` | Keep updated with CPython 3.13/3.14 point releases. |
| `LNG-02` | Numerical computing | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench2_real_python_cliff.py`, `numpy 2.5.1 & scipy 1.18.0 validated on 51 MiB CSV (631 ms)` | Validate unmodified live CoW branching with NumPy/SciPy loaded. |
| `LNG-03` | Data processing | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/wasix/dylink/src/runtime/graph.rs`, `benchmarks/wlk/wasix_imports.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/analytics.json` | Verified pandas 3.0.4 and DuckDB 1.5.5+wasix.2 offline in the same guest. Tested numeric precision, copy-on-write, query recovery and empty input. Cold loading remains expensive. |
| `LNG-04` | Machine learning | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench2_real_python_cliff.py`, `scikit-learn 1.8.0 LogisticRegression validated (3,198 ms Cranelift)` | Validate partial_fit Cython model branching & rewind in ChronoLab. |
| `LNG-05` | Databases | `P0-Launch` | **Validated** | `benchmarks/omniworld/omniworld_core.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/guest_database.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/database.json` | Verified SQLAlchemy 2.1.10 with CPython 3.13.15 and SQLite 3.53.3 on macOS arm64. Covered file durability across guest processes within one sandbox, rollback and nested transactions. |
| `LNG-06` | Data validation | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/images/wasix_image.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/wheels.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/validation.json` | Verified Pydantic 2.13.4 and its compiled WASIX pydantic-core 2.46.4, strict validation, JSON errors and TypeAdapter reuse. |
| `LNG-07` | Mathematical verification | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/images/grade_math.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/test_math_image.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/wasix_image.py` | SymPy 1.14 and mpmath 1.3 verified inside the pinned CPython WebC with exact bounded polynomial equivalence. The interpreter stays warm for one batch only. |
| `LNG-08` | Testing | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/images/guest_pytest.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/testing.json`, `vendor/wasmer-next/lib/sdk/rl-python/images/test_testing_image.py` | Verified pytest and Hypothesis with pinned pure wheels inside WASIX. Covered collection, generated data, assertion failures, skips, empty runs and recovery on macOS arm64. |
| `LNG-09` | Web applications | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench2_real_python_cliff.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/guest_web.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/web.json` | FastAPI 0.168.1 and Starlette 1.10.0 handled real HTTPX ASGI requests in the sandbox with the WASIX Pydantic core. The shared-memory host bridge is tracked under LNG-21. |
| `LNG-10` | Serialization | `P1` | **Partially Implemented** | `stdlib json/struct validated` | Compile Rust orjson/msgpack WASIX wheels. |
| `LNG-11` | Code analysis | `P1` | **Not Implemented** | — | Compile C regex and tree-sitter grammar wheels to WASIX. |
| `LNG-12` | JavaScript/TypeScript | `P1` | **Partially Implemented** | `QuickJS / WinterJS WASIX packages exist in ecosystem` | Add JS/TS grading & branching benchmark to unified suite. |
| `LNG-13` | Systems languages | `P0-Launch` | **Validated** | `benchmarks/forge-1m/guest/forge_arm.c`, `benchmarks/rl-bench/bench4_locked_servers_and_crashes.py`, `Clang wasm32 SIMD C/C++ & Rust guests validated` | Bundle in-sandbox Wasm clang/lld for compile-and-grade coding RLVR. |
| `LNG-14` | Additional runtimes | `P2` | **Partially Implemented** | `WASIX PHP 8.x exists in Wasmer registry` | Benchmark PHP/WordPress & Lua CoW branching. |
| `LNG-15` | Package distribution | `P0-Scale` | **Partially Implemented** | `vendor/wasmer-next/lib/package/` | Publish curated RL/Data Science WASIX wheel bundle. |
| `LNG-16` | Dependency compatibility | `P0-Scale` | **Not Implemented** | — | Build automated top-50 RL requirements.txt smoke matrix. |
| `LNG-17` | Unmodified package branching | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/instance.rs`, `vendor/wasmer-engine/lib/engine/src/entities/table/mod.rs`, `benchmarks/omniworld/engine/src/py_vm.rs` |  |
| `LNG-18` | Automated Anybuild PyPI-to-WASIX wheel farm | `P0-Scale` | **Not Implemented** | — | Build automated PyO3/Cython/CMake WASIX cross-build pipeline. |
| `LNG-19` | Columnar dataframes (Polars, PyArrow) | `P1` | **Not Implemented** | — | Port Rust Polars PyO3 ABI to WASIX. |
| `LNG-20` | Python HTTP & async client stack | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench2_real_python_cliff.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/clients.json`, `vendor/wasmer-next/lib/sdk/rl-python/images/guest_clients.py` | Verified requests, urllib3, HTTPX, aiohttp and secure WebSockets inside WASIX. HTTPX and aiohttp also passed authenticated outbound requests to one allowed local host port, with a negative control. |
| `LNG-21` | Zero-socket in-memory ASGI / WSGI bridge | `P0-Launch` | **Partially Implemented** | `vendor/wasmer-next/lib/sdk/rl-python/images/guest_bridge.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/bridge_apps.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/bridge.json` | FastAPI and Flask both run through checked guest memory. The first complete host measurements were 110.42 and 141.83 microseconds at the median. Neither framework met the required 20 microseconds across three comparisons. |
| `LNG-22` | Enterprise Office, PDF & HTML libraries | `P1` | **Not Implemented** | — | Verify pure-Python + C-ext document wheels for finance/consulting gyms. |
| `LNG-23` | Pure-WASIX POSIX shell & coding CLI bundle | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/images/shell_image.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/shell.json`, `vendor/wasmer-next/lib/sdk/rl-python/images/prepare_shell.py` | Validated dash and Git with ripgrep, jq, sed, awk, patch, diff and tar in one offline WASIX toolset. Covered edits, archive recovery, binary input, indexing, commits, branches, diff, restore and fsck on macOS arm64. External remotes and optional scripting helpers are out of scope. |
| `LNG-24` | External DB wire drivers | `P1` | **Not Implemented** | — | Test pure-Python pg8000/psycopg & redis-py over wlk-vnet. |
| `LNG-25` | Compiled SIMD physics & robotics engines | `P1` | **Partially Implemented** | `benchmarks/forge-1m/guest/forge_arm.c`, `7-DOF Franka Panda contact-physics guest validated at 1M scale` | Compile full MuJoCo C engine to SIMD Wasm with sub-us branching. |

### 4. Deterministic Execution & Virtual Environment

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `DET-01` | Virtual clocks | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `Deterministic clock_time_get verified across 1,000-turn replay` | Integrate configurable clock step policy into wlk-kernel. |
| `DET-02` | Seeded randomness | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `benchmarks/forge-1m/`, `SplitMix64 WASI random_get + 1M bit-exact hash parity` | Expose per-world RNG seed in unified SDK. |
| `DET-03` | RNG state restoration | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `Kernel PRNG + Python Mersenne Twister restored bit-for-bit` | Include NumPy PCG64 BitGenerator state test in ChronoLab. |
| `DET-04` | Deterministic replay | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `1,000 verified turns, 5 matching state fingerprints (INF-09a)` | Extend replay verification across multi-sandbox virtual networks. |
| `DET-05` | Event recording | `P1` | **Validated** | `vendor/wasmer-next/wlk/crates/record/`, `vendor/wasmer-next/wlk/crates/trace/`, `vendor/wasmer-next/wlk/crates/record/src/lib.rs` | Bounded syscall and trajectory export verified. Pointed-to guest memory requires explicit application capture. |
| `DET-06` | Virtual filesystem | `P0-Launch` | **Validated** | `vendor/wasmer-next/wlk/crates/vfs-overlay/`, `benchmarks/omniworld/engine/src/py_vm.rs`, `Shared 1,819-file RAM base FS + per-world CoW overlay` | Benchmark large multi-thousand-file repo overlays. |
| `DET-07` | Virtual networking | `P1` | **Validated** | `vendor/wasmer-next/wlk/crates/vnet-switch/`, `vendor/wasmer-next/wlk/crates/kernel/src/tests/net/switch.rs`, `benchmarks/wlk/switch.py` | 1,024 WLK kernels routed TCP and UDP on one switch. This benchmark does not run Wasm guest code. |
| `DET-08` | Network event replay | `P1` | **Validated** | `vendor/wasmer-next/wlk/crates/record/`, `vendor/wasmer-next/wlk/crates/record/src/network.rs`, `benchmarks/wlk/socket_replay.py` | Virtual TCP and UDP socket traffic verified with the opt-in recorder. Connection setup and DNS are separate operations. |
| `DET-09` | State fingerprinting | `P0-Launch` | **Validated** | `benchmarks/omniworld/omniworld_core.py`, `SHA-256 state_fingerprint() across SQLite+gen+VFS` | Add engine-level fast Blake3 dirty-page memory hasher. |
| `DET-10` | Deterministic scheduling | `P1` | **Partially Implemented** | `vendor/wasmer-next/lib/wasix/exec/src/cooperative.rs`, `Cooperative scheduler foundation in wasix/exec` | Enforce deterministic thread turn quanta when deterministic mode is on. |
| `DET-11` | Host callback recording | `P1` | **Validated** | `vendor/wasmer-next/wlk/crates/record/src/callback.rs`, `benchmarks/wlk/callback.py`, `records/DET-11/02-experiment-and-benchmark.json` | Byte-level host callback recording and replay verified. Language adapters remain tracked separately. |
| `DET-12` | Controlled numerical determinism | `P1` | **Partially Implemented** | `benchmarks/forge-1m/`, `100% bit-identical hashes between Wasmer 7 & Wasmer 8 on arm64` | Document NaN canonicalization and BLAS thread-reduction determinism. |

### 5. Parallel & Distributed Execution

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `PAR-01` | Parallel sandbox execution | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench1_batch_stragglers.py`, `4,096 fresh sandboxes in 305.2 ms across 16 cores` | Expose in unified WorldPool SDK. |
| `PAR-02` | Vectorized environments | `P0-Launch` | **Validated** | `benchmarks/forge-1m/`, `benchmarks/omniworld/`, `1M robotic arms @ 159,908 eps/s; 32,768 Python+SQLite worlds` | Wrap in Gymnasium VectorEnv Python interface. |
| `PAR-03` | Batch stepping | `P0-Launch` | **Validated** | `benchmarks/forge-1m/src_shared/forge_runner.rs`, `benchmarks/omniworld/engine/src/main.rs`, `Batch stepping verified across 16 threads` | Expose zero-copy batch action/obs tensors in PyO3. |
| `PAR-04` | Batch verification | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench3_stability_and_cheating.py`, `benchmarks/rl-bench/bench4_locked_servers_and_crashes.py`, `1,000 reward programs graded in 27.1 ms (150 crashes isolated)` | Add Python/SQL/JS polyglot batch grader API. |
| `PAR-05` | Shared-memory communication | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `benchmarks/omniworld/engine/src/py_vm/exchange.rs`, `benchmarks/omniworld/engine/src/world_fixture.rs` | OmniWorld uses checked binary results with a snapshot-aware ring in guest memory. This path has one owner per Store. |
| `PAR-06` | Work-stealing scheduler | `P1` | **Validated** | `benchmarks/forge-1m/src_shared/forge_runner.rs`, `benchmarks/omniworld/engine/Cargo.toml`, `benchmarks/omniworld/engine/Cargo.lock` |  |
| `PAR-07` | Asynchronous execution | `P0-Scale` | **Implemented** | `vendor/wasmer-engine/lib/engine/src/entities/store/async_.rs`, `Async call_async support in wasmer-engine` | Integrate async suspension with GPU inference batching. |
| `PAR-08` | Priority scheduling | `P1` | **Validated** | `vendor/wasmer-next/lib/sdk/world/src/lib.rs`, `vendor/wasmer-next/lib/sdk/world/src/admission.rs`, `vendor/wasmer-next/lib/sdk/world/src/admission/priority.rs` |  |
| `PAR-09` | Backpressure | `P1` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/_admission.py`, `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/fusion_server.py`, `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/_metrics.py` | The local HTTP service and native Rust batch pools have admission controls. Host-level policies are opt-in. Distributed enforcement is separate. |
| `PAR-10` | NUMA-aware scheduling | `P1` | **Not Implemented** | — | Pin worker Stores and CoW base memfds per Linux NUMA socket. |
| `PAR-11` | Distributed worker pools | `P1` | **Not Implemented** | — | Build gRPC distributed rollout coordinator. |
| `PAR-12` | Autoscaling | `P1` | **Not Implemented** | — | Add K8s HPA / queue-lag autoscaler metrics. |
| `PAR-13` | Elastic cloud bursting | `P2` | **Not Implemented** | — | Overflow local BYOC workers to Managed Cloud. |
| `PAR-14` | Environment migration | `P1` | **Not Implemented** | — | Build on CHK-14..16 delta checkpoint transfer. |
| `PAR-15` | Failure recovery | `P1` | **Not Implemented** | — | Retry lost rollout shards from last persisted checkpoint. |

### 6. Reinforcement Learning Infrastructure

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `RL-01` | Environment lifecycle | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `OmniWorld boot / step / rewind-reset / drop lifecycle` | Standardize Rust & Python trait. |
| `RL-02` | Observation interface | `P0-Launch` | **Validated** | `benchmarks/omniworld/omniworld_core.py`, `16-dim float vector + text/SQL outputs` | Support structured dict, tensor, and token/text observations. |
| `RL-03` | Action interface | `P0-Launch` | **Validated** | `benchmarks/omniworld/omniworld_core.py`, `Discrete actions & arbitrary Python code execution` | Add multi-tool JSON/code action parser for ChronoLab LLM mode. |
| `RL-04` | Stateful multi-turn execution | `P0-Launch` | **Validated** | `benchmarks/omniworld/omniworld_core.py`, `40-to-1,000 turn stateful SQLite+Python episodes` | Extend to pandas + online scikit-learn state in ChronoLab. |
| `RL-05` | Parallel rollouts | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `16-core parallel rollouts & 256-way crisis fan-out` | Package for grouped GRPO prompt batches. |
| `RL-06` | Reward execution | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench3_stability_and_cheating.py`, `0.0% reward variance under 95%+ CPU load` | Package reusable SQL/pytest/math verifier library. |
| `RL-07` | Private verifiers | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench3_stability_and_cheating.py`, `Split-sandbox verifier blocked 25/25 reward-hacking attacks` | Add read-only CoW snapshot mount between agent and verifier sandboxes. |
| `RL-08` | Trajectory collection | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/rl.rs`, `TrajStep + GAE trajectory buffers` | Export trajectories in Parquet / HuggingFace Dataset format (RL-19). |
| `RL-09` | Infrastructure fault handling | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench4_locked_servers_and_crashes.py`, `150/150 fatal C traps isolated and tagged cleanly` | Standardize FaultKind enum in SDK responses. |
| `RL-10` | Grouped rollout execution | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `8-way counterfactual group rollouts per state` | Wire directly into Qwen2.5 LoRA GRPO loop. |
| `RL-11` | PPO integration | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/rl.rs`, `5-seed clipped PPO + GAE bit-matched against Native Python (18.791 vs 18.791)` | Add PyTorch Recurrent PPO & CleanRL/TRL wrappers. |
| `RL-12` | GRPO integration | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/rl.rs`, `vendor/wasmer-next/lib/sdk/rl-python/images/chronolab.json`, `vendor/wasmer-next/lib/sdk/rl-python/images/prepare_bridge.py` |  |
| `RL-13` | Tree-GRPO support | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `benchmarks/omniworld/incident_rollout.py`, `benchmarks/omniworld/incident_grpo.py` |  |
| `RL-14` | MCTS support | `P1` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `Stage 3B Depth 8 beam-MCTS caught Turn-7 bankruptcy trap (+1.63 lift)` | Add PUCT value/prior MCTS helper in Python SDK. |
| `RL-15` | Long-horizon episodes | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `1,000 live turns with the guest horizon checked at each step (INF-09a)` | Stress-test 5,000-turn episodes for zero heap drift. |
| `RL-16` | Multi-agent environments | `P1` | **Implemented** | `vendor/wasmer-next/lib/sdk/multi-agent/src/environment.rs`, `vendor/wasmer-next/lib/sdk/multi-agent/src/grants.rs`, `vendor/wasmer-next/lib/sdk/multi-agent/src/seat.rs` | Conformance with the real PettingZoo package was not run (not installed locally). Writes on an open TCP connection are not held to a turn. Guest clocks are real time. Agents are limited to 253 on one host and one switch, and an environment cannot be checkpointed or forked. Tested on macOS arm64 only. |
| `RL-17` | Branch pruning | `P1` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `Beam-width=8 pruning & bankrupt-branch pruning (160/256 pruned)` | Add configurable memory-budget & value-threshold pruners. |
| `RL-18` | Reward parity testing | `P0-Launch` | **Validated** | `benchmarks/omniworld/results/`, `Cell A (Native Python) == Cell B (Wasmer 8) to 3 decimal places (18.791)` | Package into automated customer parity CLI (INF-17). |
| `RL-19` | Replay datasets | `P1` | **Implemented** | `vendor/wasmer-next/lib/sdk/replay-dataset/src/trajectory.rs`, `vendor/wasmer-next/lib/sdk/replay-dataset/src/tree.rs`, `vendor/wasmer-next/lib/sdk/replay-dataset/src/import.rs` | No recorder saves branch trees, so callers of World::fork must add the nodes; the Qwen tree trainer (RL-13a) is not wired to it. The command reads JSON Lines only; tapes and trees need the Rust API. No Python binding. Observations and actions are int32 or bytes, not float vectors. Column names follow LeRobot but its loader was not run. No competing RL recorder was measured, only PyArrow. Built on macOS arm64 only. |
| `RL-20` | Environment registry | `P1` | **Implemented** | `vendor/wasmer-next/lib/sdk/env-registry/src/manifest.rs`, `vendor/wasmer-next/lib/sdk/env-registry/src/package.rs`, `vendor/wasmer-next/lib/sdk/env-registry/src/registry.rs` | Rust API over a local directory. No CLI or Python binding, HTTP client or server, signatures (SEC-21) or host cap on a package's limits. Only import-free worlds with discrete integer spaces can be loaded. No hosted environment registry was compared. |
| `RL-21` | Dead-group hindsight rewind rescue | `P1` | **Validated** | `benchmarks/omniworld/engine/src/incident.rs`, `benchmarks/omniworld/incident_rollout.py`, `benchmarks/omniworld/test_incident_recovery.py` |  |
| `RL-22` | Step-level counterfactual credit (Vine-GRPO) | `P1` | **Validated** | `benchmarks/omniworld/engine/src/rl.rs`, `benchmarks/omniworld/incident_grpo.py`, `benchmarks/omniworld/test_turn_credit.py` |  |
| `RL-23` | Sandboxed host tool & sub-LLM RPC | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/src/commands.rs`, `vendor/wasmer-next/lib/sdk/rl-python/src/commands/guest_rpc.py`, `vendor/wasmer-next/lib/sdk/rl-python/src/commands/rpc.rs` | Named byte callbacks and replay are verified on WASIX Python. The provider must supply its own deadline and protect its results. The Monty API is tracked under INT-02. |
| `RL-24` | Async off-policy rollout buffer | `P0-Scale` | **Not Implemented** | — | Build policy-versioned async rollout queue for vLLM + veRL. |
| `RL-25` | Anti-reward-hacking canary & monkey-patch traps | `P0-Launch` | **Partially Implemented** | `benchmarks/rl-bench/bench3_stability_and_cheating.py`, `benchmarks/omniworld/chronolab_tools.py`, `benchmarks/omniworld/chronolab_inspect.py` | The 40 cases are controlled defensive fixtures. Independent model-driven validation of the private grading boundary is still outstanding. |
| `RL-26` | Hard-state snapshot mining (Failure Bank) | `P1` | **Implemented** | `vendor/wasmer-next/wlk/crates/failure-bank/src/lib.rs`, `vendor/wasmer-next/wlk/crates/failure-bank/src/tree.rs`, `benchmarks/omniworld/engine/src/failure_bank.rs` | No training run yet shows better learning from banked states. The bank is in memory only and has no Python binding, so the Python trainers cannot use it yet. Tested on macOS arm64 only. No external replay buffer was measured. |
| `RL-27` | Multi-modal binary observation framing | `P2` | **Implemented** | `vendor/wasmer-next/wlk/crates/observation-frames/src/lib.rs`, `vendor/wasmer-next/wlk/crates/observation-frames/src/header.rs`, `vendor/wasmer-next/lib/sdk/world/src/batch.rs` | Not Validated. An eight-lane Python pool step on 84x84x4 screens took 148 us at p50, slower than Gymnasium SyncVectorEnv (29 us, no isolation) and shared-memory AsyncVectorEnv (124 us). At p99, a fully read 84x84x4 view (3.8 us) was slower than a copy (3.3 us), and a 64-frame batch (344 us) was slower than copying and concatenating (315 us). WorldEnv, WorldVectorEnv and OpenEnv still describe integer observations only. The host does not decode PNG. No DLPack capsule or GPU transfer, no WASIX or C guest helper, single-threaded batch copy. Built and measured on macOS arm64 only; Linux checkpoint copying was not measured. |
| `RL-28` | Turnkey public leaderboard adapters | `P0-Launch` | **Partially Implemented** | `benchmarks/leaderboards/pinned.py`, `benchmarks/leaderboards/math500.py`, `benchmarks/leaderboards/guest_math500.py` | Remaining adapter work includes Vending-Bench. Verify official coverage before reporting any ranking. Vending-Bench needs access to the official evaluator. |

### 7. Long-Horizon Agent Infrastructure

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `AGT-01` | Persistent agent environments | `P0-Scale` | **Not Implemented** | — | Validate 24-72h Agent Marathon soak. |
| `AGT-02` | Durable execution | `P0-Scale` | **Not Implemented** | — | Build on CHK-13 persistent checkpoints + AGT-22 cassette proxy. |
| `AGT-03` | Suspend and resume | `P0-Scale` | **Partially Implemented** | `benchmarks/omniworld/engine/src/py_vm.rs`, `In-RAM CoW snapshot/restore working` | Add disk/NVMe page-out suspend (AGT-21). |
| `AGT-04` | Automatic checkpointing | `P0-Scale` | **Not Implemented** | — | Auto-checkpoint at every N tool turns or external side-effect boundary. |
| `AGT-05` | Agent recovery | `P0-Scale` | **Partially Implemented** | `benchmarks/omniworld/engine/src/py_vm.rs`, `In-memory rewind after crash/bankruptcy working` | Automate supervisor crash-restart from disk checkpoint. |
| `AGT-06` | Persistent workspaces | `P0-Scale` | **Partially Implemented** | `vendor/wasmer-next/wlk/crates/vfs-overlay/` | Persist OverlayFs upper layers across restarts. |
| `AGT-07` | Tool execution | `P0-Launch` | **Validated** | `benchmarks/omniworld/`, `vendor/wasmer-next/lib/sdk/rl-python/images/guest_tools.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/shell_image.py` | Ran real WASIX Python, dash, jq, SQLite and a local ASGI API in one shared workspace. Verified rollback and workspace separation. No external network or durable recovery implied. |
| `AGT-08` | External tool connectivity | `P1` | **Validated** | `vendor/wasmer-next/wlk/crates/policy/`, `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/credentials.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_credentials.py` | The RPC gateway grants exact read operations with host-selected HTTPS endpoints. A guest cannot supply headers, URLs or bodies. General socket egress and write idempotency remain separate. |
| `AGT-09` | MCP integration | `P1` | **Not Implemented** | — | Expose MCP client/server transport over WASIX stdio/SSE. |
| `AGT-10` | Agent branching | `P1` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `Live Python+SQLite+VFS branching validated` | Expose high-level agent speculative branch API. |
| `AGT-11` | Multi-agent orchestration | `P1` | **Not Implemented** | — | Build supervisor DAG/swarm router over WorldPool. |
| `AGT-12` | Agent messaging | `P1` | **Partially Implemented** | `vendor/wasmer-next/wlk/crates/vnet-switch/` | Add low-latency in-memory pub/sub mailbox channel. |
| `AGT-13` | Event-driven execution | `P1` | **Not Implemented** | — | Trigger <10 ms CoW wake from webhook/queue ingress. |
| `AGT-14` | Scheduled execution | `P1` | **Not Implemented** | — | Add cron trigger waking hibernated checkpoints. |
| `AGT-15` | Human approval gates | `P1` | **Not Implemented** | — | Checkpoint & suspend on policy-flagged external actions until approved. |
| `AGT-16` | Idempotent tool execution | `P0-Scale` | **Not Implemented** | — | Deduplicate outbound tool calls by (agent_id, turn, call_hash). |
| `AGT-17` | Side-effect tracking | `P0-Scale` | **Implemented** | `vendor/wasmer-next/wlk/crates/record/src/ledger.rs`, `vendor/wasmer-next/wlk/crates/record/src/ledger/tests.rs`, `vendor/wasmer-next/lib/sdk/world/tests/side_effects.rs` | Wins or ties every system measured (JSONL chain, SQLite, immudb). Held at Implemented, not Validated: Trillian/Tessera, the strongest tamper-evident logs, were not measured, and Linux is untested. Single-writer full-sync latency is a tie at the hardware bound (4.27 ms vs a 4.20 ms raw F_FULLFSYNC floor); beating it needs a power-loss-protected cache, persistent memory or replicated acknowledgement. Trillian/Tessera not measured (Go toolchain needs owner approval). Inclusion proofs only, no consistency proofs. Linux untested. |
| `AGT-18` | Transaction compensation | `P1` | **Not Implemented** | — | Register saga compensation handlers for committed external calls. |
| `AGT-19` | Agent resource budgets | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/store/mod.rs`, `vendor/wasmer-next/lib/sdk/world/src/budget.rs`, `vendor/wasmer-next/lib/sdk/world/src/lib.rs` | Cumulative host fuel and invocation limits verified on scalar guests. Persistence of a host balance across process restarts is external. |
| `AGT-20` | Persistent execution history | `P1` | **Not Implemented** | — | Build timeline viewer over saved checkpoints & tool logs. |
| `AGT-21` | Scale-to-zero hibernation (0 MB idle RAM) | `P0-Scale` | **Implemented** | `vendor/wasmer-engine/lib/vm/src/cow_memory/file_image.rs`, `vendor/wasmer-engine/lib/engine/src/entities/world_hibernation.rs`, `benchmarks/omniworld/engine/src/agt21_bench.rs` | Local files only (S3 not done). Images (11.95 MB delta per world plus a shared base) are still larger than compressed WCHK (6.72 MB) and native pickle (1.7 MB, not equivalent: loses the open transaction). The under-10 ms p99 holds on a machine that is not saturated; it is not held at load 16 and above on 16 cores, and a cold delta over a cold base missed it in one run of five (13.2 ms). The first wake of each kind of world, which learns the working set, takes about 13 ms. A new worker process needs 158 ms (Linux guest) to over 1 s (loaded Mac) before it can wake; owned by feat/eng-05a-isolated-python-starts and feat/int-02a-compiled-sessions. Linux fsync and cold-disk wake not measured (guest images on tmpfs). CRIU/Firecracker not measured on this machine. |
| `AGT-22` | Outbound HTTP cassette proxy & idempotency gateway | `P0-Scale` | **Implemented** | `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/cassette.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_cassette.py`, `vendor/wasmer-next/lib/sdk/rl-python/cassette.md` | Host-tool HTTP calls are journalled with stable Idempotency-Key values; killed hosts resumed with zero duplicate effects, and unkeyed calls wait for a host decision instead of repeating. Not Validated: a cold restart of the Python guest took 1.74 s from kill to next request, slower than Restate (0.58 s) and DBOS (1.36 s), because each sandbox compiles CPython again. A booted standby takes over in 15.6 ms. No transparent TLS proxy for raw guest sockets (AGT-22b). |
| `AGT-23` | Speculative dry-run world fork | `P1` | **Not Implemented** | — | Add world.fork(dry_run=True) with outbound network blocked. |
| `AGT-24` | Live code & schema hot-migration | `P1` | **Not Implemented** | — | Decouple code base image upgrades from persistent data overlay. |
| `AGT-25` | Zero-secret host credential broker | `P0-Launch` | **Validated** | `vendor/wasmer-next/wlk/crates/policy/src/lib.rs`, `vendor/wasmer-next/lib/sdk/rl-python/src/commands/rpc.rs`, `vendor/wasmer-next/wlk/crates/policy/tests/manifest.rs` | Fixed HTTPS reads with bearer and X-API-Key authentication were verified against a private TLS service. The endpoint and response projection must be trusted. No customer credentials were used. |

### 8. Real-Time Execution Infrastructure

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `RT-01` | Low-latency execution | `P0-Launch` | **Validated** | `benchmarks/omniworld/`, `benchmarks/forge-1m/`, `records/INF-09a/02-experiment-and-benchmark.json` | Eliminate remaining stdout string parsing via binary buffers. RT-01f is a local experiment. Check Linux and other compiler tiers before promoting borrowed name lookup. RT-01g is a local experiment. Check Linux and other compilers. Isolated signature changes still trailed alpha 5 for 10 and 1,000 imports. RT-01h is a local experiment. Check Linux and other compiler tiers. Both async and deferred calls still trailed alpha 5. RT-01i is a local experiment. Investigate the slower suspendable and synchronous control rows before promotion. RT-01k is a local experiment. Check Linux and compiler tiers before promotion. The synchronous import control regressed 0.50% and the suspendable case still trails alpha 5. RT-01j is a local experiment. Deferred calls still trailed alpha 5 and one control regressed against main. RT-01e is a local experiment. Investigate three call regressions and the remaining gap to alpha 5 on callbacks reading host state. RT-01l is a local experiment. Check compiler tiers and native Linux performance before promotion. Recheck the 0.95% regression in the typed addition control. The environment path still took 2.47% longer than alpha 5. RT-01n is a local experiment. Check 20-argument performance before promotion. It was 3.03% slower than main. The new stack frame uses 16 extra bytes on this macOS build. Verify LLVM and Singlepass. RT-01o is an isolated local experiment. Singlepass still fails a host-error test on macOS arm64. A 256-byte read against alpha 5 and both large frame copies remain inconclusive in the official test. |
| `RT-02` | Predictable tail latency | `P0-Launch` | **Validated** | `benchmarks/omniworld/results/wasmer8_omniworld_results.json`, `benchmarks/omniworld/engine/src/live_load/tests.rs`, `benchmarks/omniworld/engine/src/live_load/tests/arrivals.rs` | The local rate sweep covers a finite stream. A sustained 24-hour deployment test is still required for a service objective. |
| `RT-03` | Preallocated memory | `P1` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `vendor/wasmer-engine/lib/vm/src/cow_memory/pool.rs`, `vendor/wasmer-engine/lib/vm/src/cow_memory.rs` |  |
| `RT-04` | CPU affinity | `P1` | **Validated** | `vendor/wasmer-next/lib/sdk/world/Cargo.toml`, `vendor/wasmer-next/lib/sdk/world/src/lib.rs`, `vendor/wasmer-next/lib/sdk/world/src/batch.rs` |  |
| `RT-05` | Priority execution queues | `P1` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/_admission.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_worker_admission.py`, `vendor/wasmer-next/lib/sdk/rl-python/sandbox_fusion.md` |  |
| `RT-06` | Deadline-aware scheduling | `P1` | **Validated** | `vendor/wasmer-next/lib/sdk/world/src/deadline.rs`, `vendor/wasmer-next/lib/sdk/world/src/lib.rs`, `vendor/wasmer-next/lib/sdk/world/src/budget.rs` |  |
| `RT-07` | Low-overhead event processing | `P1` | **Not Implemented** | — | Benchmark 1M+ msg/s ring-buffer event ingestion. |
| `RT-08` | Shared-memory ring buffers | `P1` | **Not Implemented** | — | Implement lock-free SPSC/MPMC host-guest ring buffers. |
| `RT-09` | Binary messaging | `P1` | **Not Implemented** | — | Replace text protocols with zero-copy flat/rkyv frames. |
| `RT-10` | High-precision timestamps | `P1` | **Implemented** | `ns-resolution monotonic timers used across benchmarks` | Expose cycle-counter / monotonic ns telemetry headers. |
| `RT-11` | Streaming interfaces | `P1` | **Not Implemented** | — | Add bidirectional streaming host-guest channel. |
| `RT-12` | Real-time resource reservation | `P2` | **Not Implemented** | — | Dedicated pinned-core reservation pools. |
| `RT-13` | Lock-free data structures | `P2` | **Not Implemented** | — | Remove GuestCtx Mutexes on single-threaded turn hot path. |
| `RT-14` | Kernel-bypass networking | `P2` | **Not Implemented** | — | Evaluate io_uring / AF_XDP host ingress. |
| `RT-15` | Latency observability | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `benchmarks/latency/Cargo.toml`, `benchmarks/latency/Cargo.lock` |  |

### 9. Financial, Trading & HFT Infrastructure

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `FIN-01` | Historical market replay | `P1` | **Partially Implemented** | `benchmarks/rl-bench/bench2_real_python_cliff.py`, `1.9M-row financial trade ledger processed in 631 ms` | Build tick-level limit-order-book replay gym. |
| `FIN-02` | Parallel strategy backtesting | `P1` | **Not Implemented** | — | Run 1,000 isolated Python/Rust strategies over shared read-only tick mmap. |
| `FIN-03` | Market-state snapshots | `P1` | **Validated** | `benchmarks/omniworld/omniworld_core.py`, `Market regime, rival prices, debt & ledger snapshotted` | Extend to full limit-order-book depth snapshots. |
| `FIN-04` | Counterfactual simulations | `P1` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `256-way counterfactual shock fan-out in 50.4 ms` | Benchmark shock counterfactuals on real market tick data. |
| `FIN-05` | Strategy isolation | `P1` | **Validated** | `benchmarks/rl-bench/bench3_stability_and_cheating.py`, `Full Wasm memory/network isolation` | Add deterministic fuel budget per tick callback. |
| `FIN-06` | Risk calculation engine | `P1` | **Partially Implemented** | `benchmarks/omniworld/omniworld_core.py`, `Covenant/VaR balance-sheet checks` | Add vectorized Monte-Carlo VaR benchmark. |
| `FIN-07` | Order-book simulation | `P1` | **Not Implemented** | — | Implement deterministic price-time priority matching guest. |
| `FIN-08` | Event ordering | `P1` | **Implemented** | `benchmarks/omniworld/omniworld_core.py`, `Strict monotonic sequence ledger` | Verify multi-venue timestamp tie-breaking. |
| `FIN-09` | Fixed-point arithmetic | `P1` | **Partially Implemented** | `benchmarks/omniworld/omniworld_core.py`, `GAAP debit==credit assertion` | Switch monetary ledgers to exact i64 micro-cents / Decimal. |
| `FIN-10` | Market data adapters | `P2` | **Not Implemented** | — | Parquet/Arrow/ITCH historical feed readers. |
| `FIN-11` | Trading execution adapters | `P2` | **Not Implemented** | — | FIX / REST simulated & gated execution sink. |
| `FIN-12` | Pre-trade risk controls | `P2` | **Not Implemented** | — | Host-enforced max position & drawdown circuit breaker. |
| `FIN-13` | Emergency kill switches | `P2` | **Implemented** | `vendor/wasmer-engine/lib/engine/src/entities/store/mod.rs`, `Store::interrupter() immediate trap` | Benchmark <10 us kill-switch latency across 1,000 sandboxes. |
| `FIN-14` | Financial audit trails | `P1` | **Validated** | `benchmarks/omniworld/omniworld_core.py`, `CoW audit.jsonl + SQLite double-entry ledger` | Add cryptographic hash-chained audit export. |
| `FIN-15` | Ultra-low-latency execution | `P2` | **Not Implemented** | — | Benchmark Wasm vs native C++ tick-to-trade nanoseconds. |

### 10. Security & Isolation

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `SEC-01` | Memory isolation | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/vm/src/memory.rs`, `bench4: 150 OOB/crash injections, 0 neighbor canary bytes touched` | Maintain across shared-buffer views. |
| `SEC-02` | Filesystem isolation | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench3_stability_and_cheating.py`, `Blocked /etc, parent dir traversal, and host FS reads` | Audit symlink escape edge cases in wlk-vfs. |
| `SEC-03` | Network isolation | `P0-Launch` | **Validated** | `vendor/wasmer-next/wlk/crates/policy/`, `benchmarks/rl-bench/bench3_stability_and_cheating.py`, `0 unauthorized socket escapes` | Test L7 DNS/HTTP policy rules (SEC-20). |
| `SEC-04` | CPU execution limits | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench3_stability_and_cheating.py`, `Blocked while True: pass bombs where Monty default hung` | Combine Cranelift fuel metering (ENG-17) + Store::interrupter(). |
| `SEC-05` | Memory limits | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `Hard 64 MiB PY_MAX_PAGES cap in LinearMemory::grow` | Test 10GB allocation bomb inside NumPy/pandas. |
| `SEC-06` | Execution interruption | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/compiler-cranelift/src/config.rs`, `vendor/wasmer-engine/lib/vm/src/interrupt_registry/unix.rs`, `vendor/wasmer-engine/lib/engine/src/entities/store/mod.rs` |  |
| `SEC-07` | Crash containment | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench4_locked_servers_and_crashes.py`, `850/850 valid tasks completed alongside 150 fatal C traps in 27.1 ms` | Test Cython/C-extension segfault containment under dlopen. |
| `SEC-08` | Capability-based permissions | `P0-Launch` | **Validated** | `vendor/wasmer-next/wlk/crates/policy/`, `vendor/wasmer-next/wlk/crates/policy/src/lib.rs`, `vendor/wasmer-next/wlk/crates/policy/tests/manifest.rs` | Explicit Python permission manifests tested on macOS arm64 with exact archive hashes, command and stdin gates, private workspace and sandbox-only loopback. The command gate covers top-level launches. |
| `SEC-09` | Secrets management | `P1` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/credentials.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_credentials.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/credential_service.py` | Synthetic credential rotation, environment separation and reflection rejection passed at the host broker. The host owns secret storage and protects previous recordings. |
| `SEC-10` | Private verifier isolation | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench3_stability_and_cheating.py`, `25/25 reward-tampering exploits blocked` | Formalize Split-Memory Verifier Vault API. |
| `SEC-11` | Cross-branch isolation | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `32,768 diverged branches + COMMIT vs ROLLBACK zero cross-talk (vs os.fork file corruption!)` | Verify across dlopen side-module globals & WAL files. |
| `SEC-12` | Unprivileged execution | `P0-Launch` | **Validated** | `benchmarks/rl-bench/bench4_locked_servers_and_crashes.py`, `4,096 sandboxes ran in 326.7 ms inside OS non-root network-denied sandbox-exec where Docker & Firecracker failed` | Validate inside Linux Apptainer/Slurm and K8s restricted pods. |
| `SEC-13` | Tenant isolation | `P1` | **Not Implemented** | — | Enforce separate OS worker processes per tenant (SEC-19). |
| `SEC-14` | Snapshot encryption | `P1` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/artifact_cache_and_dag.rs`, `records/ENG-20/02-experiment-and-benchmark.json (BLAKE3-Keyed-XOF-256 Encrypt-then-MAC at 610.2 MB/s encrypt / 614.0 MB/s decrypt)` | Add external KMS key-wrapping hook for enterprise BYOC. |
| `SEC-15` | Artifact signing | `P1` | **Not Implemented** | — | Ed25519 signature check on .wasmu and base snapshots. |
| `SEC-16` | Security auditing | `P0-Scale` | **Partially Implemented** | `benchmarks/rl-bench/bench3_stability_and_cheating.py`, `25-attack internal exploit suite` | Expand automated fuzzing & external audit checklist. |
| `SEC-17` | Egress controls | `P1` | **Implemented** | `vendor/wasmer-next/lib/scope-sidecar/`, `vendor/wasmer-next/wlk/crates/kernel/src/net.rs`, `vendor/wasmer-next/wlk/crates/policy/` | SEC-17a-c: transport-aware admission, ScopePolicy (digest-bound host and CIDR rules, DNS pinning, hard blocks, technique gates, structured denials) and the unified-scope sidecar that confines real WASIX guests, proven end to end. Remaining: raw IP and ICMP are never granted (route to an OS sandbox); no SNI inspection, so DoH fronted by an in-scope host is not caught; the host network is Unix-only (Windows through WSL2). |
| `SEC-18` | Resource exhaustion protection | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/engine/src/entities/cow_vfs.rs`, `vendor/wasmer-engine/lib/engine/tests/cow_vfs_fd_quotas_and_diff.rs`, `benchmarks/omniworld/engine/src/chk21_bench.rs` |  |
| `SEC-19` | Process-per-tenant + hardware MPK isolation | `P1` | **Not Implemented** | — | Isolate tenants across separate seccomp-jailed OS worker pools. |
| `SEC-20` | Prompt-injection DLP & DNS/egress firewall | `P1` | **Partially Implemented** | `vendor/wasmer-next/lib/scope-sidecar/`, `vendor/wasmer-next/wlk/crates/policy/src/scope.rs`, `vendor/wasmer-next/wlk/crates/policy/tests/dns_firewall.rs` | SEC-20a and SEC-17c: guests resolve names only through the namespace resolver, judged per name; other resolvers, resolution ports, well-known DoH and DoT names and addresses, and rebinding answers are refused, logged, and shown refused for a real WASIX guest. Not done: matching outbound URLs or DNS labels against workspace secret fingerprints (DLP), and SNI inspection for resolvers not on the built-in list. |
| `SEC-21` | Verifiable rollout receipts | `P2` | **Implemented** | `vendor/wasmer-next/wlk/crates/rollout-receipt/`, `vendor/wasmer-next/lib/sdk/world/src/receipt.rs`, `vendor/wasmer-next/lib/sdk/world/tests/receipt.rs` | Rust API for numeric World environments, tested on macOS arm64 only. No Python binding, no receipts for WASIX or Python guests, no branch-tree receipts and no cross-CPU verification run. No other receipt product was measured. |
| `SEC-22` | Linux host outer jail (seccomp-bpf + Landlock) | `P0-Scale` | **Implemented** | `benchmarks/omniworld/engine/src/incident.rs`, `benchmarks/omniworld/engine/src/sec22_bench.rs`, `benchmarks/security/jail_comparison.py` | All five gates pass and every escape attempt is stopped on ARM64 and x86-64 Linux 6.1. On the same probes bubblewrap stopped 30 of 49 and firejail 30 of 49, and added about 0.9 ms and 38 ms to startup against our 0.22 ms. Not yet validated: nsjail, minijail, the Firecracker jailer and gVisor are unmeasured; namespace jails hide file metadata and process lists that this jail leaves visible; timings came from a heavily loaded host; no physical Linux host; LLVM and Singlepass not run under the jail; Landlock TCP and scoping rules untested on ABI 2 kernels. |
| `SEC-23` | SOC 2 / HIPAA / Zero-Data-Retention mode | `P1` | **Validated** | `vendor/wasmer-engine/lib/vm/src/cow_memory.rs`, `vendor/wasmer-engine/lib/engine/src/entities/cow_vfs.rs`, `records/ENG-20/02-experiment-and-benchmark.json (volatile zero_on_drop scrubbed 32.75 MiB arena in 4.20 ms / 8.01 us per 64KiB page; 0.0% overhead disabled)` | Expose ZDR compliance toggle in SDK & tenant policy config. |
| `SEC-24` | Hardware attestation and confidential computing | `P1` | **Not Implemented** | — | None. SEC-21 receipts are software-only. |
| `SEC-25` | Desktop sandboxes for computer-use agents | `P1` | **Not Implemented** | — | Depends on GPU-08 for windows and input. |

### 11. Developer SDKs & APIs

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `SDK-01` | Python SDK | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/`, `vendor/wasmer-next/lib/sdk/rl-python/src/lib.rs`, `vendor/wasmer-next/lib/sdk/rl-python/pyproject.toml` | An installed local wasmer-rl wheel provides native world calls and shared read-only snapshots on Python 3.11+. No PyPI release or Linux wheel was attempted. |
| `SDK-02` | Rust SDK | `P0-Launch` | **Validated** | `vendor/wasmer-engine/lib/engine/`, `benchmarks/omniworld/engine/`, `vendor/wasmer-next/lib/sdk/world/src/lib.rs` | Local native Rust API verified on macOS for bounded, import-free numeric Wasm modules. The sibling SDK handles WASIX packages. |
| `SDK-03` | JavaScript SDK | `P1` | **Partially Implemented** | `vendor/wasmer-next/lib/napi/`, `vendor/wasmer-next/lib/sdk/js/`, `napi and JS bindings crates present` | Expose snapshot/fork/rewind APIs to Node/TS. |
| `SDK-04` | Environment creation | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `vendor/wasmer-next/lib/sdk/world/src/lib.rs`, `vendor/wasmer-next/lib/sdk/rl-python/src/lib.rs` | Rust and Python can create bounded worlds directly or from reusable immutable builder configurations. Resource policies beyond pages and fuel are tracked under SDK-15. |
| `SDK-05` | Execution | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `vendor/wasmer-next/lib/sdk/rl-python/src/commands.rs`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_commands.py` | Typed exports, offline WebC commands and Python source execution verified on macOS arm64 with real local Python, Bash and coreutils. Linux and numeric snapshots of command processes are outside this evidence. |
| `SDK-06` | Environment stepping | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `vendor/wasmer-next/lib/sdk/world/src/lib.rs`, `vendor/wasmer-next/lib/sdk/rl-python/src/lib.rs` | Scalar numeric environment protocol verified in Rust and Python. Gymnasium adapters are tracked under INT-07. |
| `SDK-07` | Batch execution | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `vendor/wasmer-next/lib/sdk/world/src/batch.rs`, `vendor/wasmer-next/lib/sdk/rl-python/src/lib.rs` | Ordered scalar batch calls verified on macOS. Tail latency at the 99th percentile increased with 4 workers in the 16-lane microbenchmark. |
| `SDK-08` | Snapshot creation | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `85.7 us CoW snapshot` | Wrap in opaque SnapshotHandle in Python/Rust SDKs. |
| `SDK-09` | Branching | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `231,556 worlds/sec CoW fork` | Expose world.fork(n=K, reseed=...) in SDK. |
| `SDK-10` | Rewinding | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `31.6 us median rewind` | Expose world.rewind(snap_id) in SDK. |
| `SDK-11` | Reset | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `env_boot via 31.6 us rewind to base_snap` | Expose world.reset(seed=...) in SDK. |
| `SDK-12` | Persistence | `P1` | **Validated** | `vendor/wasmer-next/lib/sdk/world/src/persistence.rs`, `vendor/wasmer-next/lib/sdk/rl-python/src/lib.rs`, `vendor/wasmer-engine/lib/engine/src/entities/world_checkpoint.rs` | Local WCHK recovery verified for identical source and limits. Use trusted local archives only. |
| `SDK-13` | Suspend and resume | `P1` | **Not Implemented** | — | Build on AGT-21 demand-paged hibernation. |
| `SDK-14` | Event subscription | `P1` | **Not Implemented** | — | Stream stdout, metrics, and trace events asynchronously. |
| `SDK-15` | Resource configuration | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `vendor/wasmer-next/lib/sdk/world/src/lib.rs`, `vendor/wasmer-next/lib/sdk/world/src/deadline.rs` | WorldConfig combines native fuel, page caps and wall limits for numeric guests, and wall time, output, VFS and network grants for WASIX. Attempts to specify numeric caps on process trees are rejected. macOS arm64 verified. |
| `SDK-16` | REST/gRPC APIs | `P1` | **Not Implemented** | — | Ship wasmer-rl-server with gRPC + REST endpoints. |
| `SDK-17` | CLI | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/cli/`, `vendor/wasmer-next/lib/cli/src/commands/world.rs`, `vendor/wasmer-next/lib/cli/tests/world.rs` | All five subcommands verified using a local macOS arm64 debug build. No installed release was changed. |
| `SDK-18` | Debugging tools | `P1` | **Validated** | `vendor/wasmer-next/lib/sdk/world/src/lib.rs`, `vendor/wasmer-next/lib/sdk/rl-python/src/lib.rs`, `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/__init__.py` | Private trajectory diagnostics verified on scalar episodes. Reports include raw global values. |

### 12. Ecosystem Integrations

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `INT-01` | SandboxFusion | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/sandbox_fusion.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_fusion.py`, `vendor/wasmer-next/lib/sdk/rl-python/sandbox_fusion.md` | The local POST /run_code server passed with the official synchronous and asynchronous Python clients. Supports Python verification and workspace-relative files. Other languages and Jupyter endpoints are outside this adapter. |
| `INT-02` | Pydantic Monty | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/monty.py`, `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/_monty_guest.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_monty.py` | Mounted sessions still copy state on displacement. A shared executor is thread local and boot requires a dedicated ABI. The WASIX Python pool reuses compiled modules, but every checkout still starts a fresh interpreter. Native WASIX reuses one immutable executable scan per compilation owner. Dynamic libraries still require separate preparation. Native SDK clients share immutable library preparation within 64 MiB of charged entries. New clients still pay for compilation and preparation. The SDK shares generated forwarding code within its library cache. Each store still binds a fresh table and a cold client still compiles. The local layout trial still initializes each interpreter separately. Reordered modules can miss the cached layout. The local lookup experiment skips the Python callback only before the first external grant. The optional compiler supports a small integer list or one literal-derived string, including conditional extension by literals and indexed characters. New branch-local names, aliases and arbitrary string operations still use WASIX. The optional compiler supports a small integer list, one literal-derived string or the size of a temporary integer dictionary. Persisting dictionaries, aliases and arbitrary string operations still use WASIX. |
| `INT-03` | veRL | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/verl.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_verl.py`, `vendor/wasmer-next/lib/sdk/rl-python/verl.md` | The veRL 0.10.0 loader, native tool, host branches and independent action-list replay were verified on CPU. No distributed or GPU training claim. |
| `INT-04` | Hugging Face TRL | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/trl.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_trl.py`, `vendor/wasmer-next/lib/sdk/rl-python/examples/trl_update.py` | GRPOTrainer was exercised with constrained two-turn Qwen sampling on CPU. General tool-call parsing and PPO were not measured. ChronoLab remains a separate training goal. |
| `INT-05` | OpenEnv | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/openenv.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_openenv.py`, `vendor/wasmer-next/lib/sdk/rl-python/openenv.md` | The non-container OpenEnv provider accepts a preselected discrete Wasmer world over a private loopback connection. Only WebSockets and health are exposed. No hosted images or arbitrary project downloads. |
| `INT-06` | Prime Verifiers | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/verifiers.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_verifiers.py`, `vendor/wasmer-next/lib/sdk/rl-python/verifiers.md` | Both requested classic interfaces are verified with Verifiers 0.3.1, WASIX Python and local scripted model replies. The Python guest is bounded to 63 completed cells per session. No hosted trainer was used. |
| `INT-07` | Gymnasium | `P0-Launch` | **Validated** | `benchmarks/omniworld/omniworld_core.py`, `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/gymnasium.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_gymnasium.py` | Gymnasium scalar and vector interfaces verified for discrete integer guests with explicit reset and no renderer. |
| `INT-08` | SkyRL | `P1` | **Not Implemented** | — | Test SkyRL trajectory runner against SandboxFusion/OpenEnv shim. |
| `INT-09` | OpenRLHF | `P1` | **Not Implemented** | — | Add remote reward server adapter for OpenRLHF. |
| `INT-10` | NVIDIA NeMo Gym | `P1` | **Not Implemented** | — | Provide NeMo Gym sandbox execution adapter. |
| `INT-11` | Tinker | `P1` | **Not Implemented** | — | Provide low-latency local/cluster verifier hook for Tinker. |
| `INT-12` | FastMCP | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/rl-python/src/commands.rs`, `vendor/wasmer-next/lib/sdk/rl-python/src/commands/rpc.rs`, `vendor/wasmer-next/lib/sdk/rl-python/src/lib.rs` | The Python provider worked with FastMCP 3.4.16 CodeMode, including cancellation. Initializing a new interpreter is expensive. Memory controls differ from the default provider. |
| `INT-13` | Pydantic AI | `P1` | **Not Implemented** | — | Provide Pydantic AI safe Python toolset backed by Wasmer 8. |
| `INT-14` | LangGraph | `P1` | **Not Implemented** | — | Map LangGraph checkpointer to Wasmer CoW world snapshots. |
| `INT-15` | Dify | `P1` | **Not Implemented** | — | Drop-in replacement for dify-sandbox HTTP code runner. |
| `INT-16` | E2B-compatible API | `P2` | **Not Implemented** | — | Compatibility gateway for E2B Python CodeInterpreter SDK. |
| `INT-17` | Ray | `P1` | **Not Implemented** | — | Wrap WorldPool as a NUMA-pinned Ray Actor. |
| `INT-18` | OpenTelemetry | `P1` | **Not Implemented** | — | Emit OTel spans & Prometheus metrics from worker daemon. |

### 13. Production Infrastructure & Commercialization

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `INF-01` | Kubernetes deployment | `P0-Launch` | **Partially Implemented** | `benchmarks/rl-bench/bench4_locked_servers_and_crashes.py`, `Non-root lockdown verified on macOS` | Ship Helm chart tested under K8s PodSecurity=restricted. |
| `INF-02` | Slurm deployment | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/Cargo.toml`, `benchmarks/omniworld/engine/Cargo.lock`, `benchmarks/omniworld/engine/src/incident.rs` |  |
| `INF-03` | Enterprise BYOC | `P0-Launch` | **Not Implemented** | — | Package offline-capable binary + license key verification. |
| `INF-04` | Air-gapped deployment | `P1` | **Validated** | `benchmarks/omniworld/engine/src/py_vm.rs`, `vendor/wasmer-next/lib/sdk/rl-python/images/mirror.py`, `vendor/wasmer-next/lib/sdk/rl-python/images/wasix_image.py` |  |
| `INF-05` | Private Registry | `P1` | **Not Implemented** | `vendor/wasmer-next/lib/backend-api/` | Support private registry auth & local OCI/webc mirror. |
| `INF-06` | Worker supervisor | `P1` | **Not Implemented** | — | Build crash-recovering multi-process supervisor daemon. |
| `INF-07` | Managed Execution Cloud | `P1` | **Not Implemented** | — | Multi-tenant Wasmer Edge RL/Episode cloud API. |
| `INF-08` | Persistent storage | `P1` | **Not Implemented** | — | S3 / GCS / local NVMe checkpoint backend. |
| `INF-09` | Monitoring | `P0-Scale` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `benchmarks/omniworld/engine/src/live_load.rs`, `benchmarks/omniworld/engine/src/live_load/tests.rs` | Live metrics are available on the local worker. Fleet-wide aggregation is separate. |
| `INF-10` | Distributed tracing | `P1` | **Partially Implemented** | `vendor/wasmer-next/wlk/crates/trace/` | Propagate traceparent across rollout requests. |
| `INF-11` | Usage metering | `P1` | **Not Implemented** | — | Meter episode-hours, completed grades, and dirty-page RAM-seconds. |
| `INF-12` | Billing | `P1` | **Not Implemented** | — | Emit signed usage rollups for BYOC & Managed Cloud billing. |
| `INF-13` | Enterprise access controls | `P1` | **Not Implemented** | — | Integrate org/token scopes with Wasmer backend. |
| `INF-14` | Audit logging | `P1` | **Not Implemented** | — | Structured JSONL security & admin audit stream. |
| `INF-15` | Rolling upgrades | `P1` | **Not Implemented** | — | Drain active episodes or checkpoint-before-restart. |
| `INF-16` | Disaster recovery | `P1` | **Not Implemented** | — | Rehydrate durable agents from object-storage checkpoints. |
| `INF-17` | Customer parity harness | `P0-Launch` | **Validated** | `vendor/wasmer-next/lib/sdk/world/src/parity.rs`, `vendor/wasmer-next/lib/sdk/rl-python/python/wasmer_rl/cli.py`, `vendor/wasmer-next/lib/sdk/rl-python/tests/test_parity.py` | Offline command validated with 1,000 generated episodes per trial. No customer data tested. |
| `INF-18` | OEM runtime licensing | `P2` | **Not Implemented** | — | Embeddable OEM daemon for GPU clouds (Runpod, Prime, etc.). |

### 14. Unified Control Plane

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `CTL-01` | Single world resource model | `P0-Launch` | **Partially Implemented** | `vendor/wasmer-next/wlk/crates/world-lifecycle/src/state.rs`, `vendor/wasmer-next/wlk/crates/world-lifecycle/src/record.rs`, `vendor/wasmer-next/lib/sdk/world-lifecycle/src/lib.rs` | One engine-free state machine and versioned record, plus a binding that takes real engine worlds from create to delete. Missing: migrate is defined but returns Unimplemented, because nothing moves a world between hosts; no SDK, benchmark or service uses the lifecycle yet; the binding does not load missing side modules; tested only on macOS arm64 with Cranelift and a small guest. |
| `CTL-02` | One control API schema | `P0-Launch` | **Not Implemented** | — | No shared schema exists. SDK-16 becomes a transport for this schema instead of a separate API. |
| `CTL-03` | One scheduler and placement engine | `P0-Launch` | **Not Implemented** | — | PAR-06, PAR-08, RT-06 and PAR-11 are separate schedulers or unbuilt. Merge them behind one placement decision. |
| `CTL-04` | One metadata and state store | `P0-Launch` | **Implemented** | `vendor/wasmer-next/wlk/crates/state-store/`, `benchmarks/state-store/`, `records/CTL-04/02-experiment-and-benchmark.json` | Single node, one process, no callers yet: worlds (CTL-01), checkpoint indexes and schedulers still have to move onto it. No distributed backend and no change notifications. All records must fit in memory, and compaction pauses commits (typically 53 ms for the slowest commit with 100,000 records). A single durable write is no faster than SQLite. Not run on Linux or Windows, and not tested against real power loss. etcd and FoundationDB were not measured. |
| `CTL-05` | Declarative world manifest | `P1` | **Not Implemented** | — | Settings are passed as code or flags today. Define the manifest and validate it at admission. |
| `CTL-06` | One policy engine | `P0-Launch` | **Not Implemented** | — | SEC-08, SEC-17 and AGT-19 each enforce their own rules. Route them through one decision point with one audit record. |
| `CTL-07` | Namespaces and ownership | `P1` | **Not Implemented** | — | No shared naming model. SEC-13, INF-11, INF-12 and INF-13 all depend on it. |
| `CTL-08` | One binary with build profiles | `P1` | **Not Implemented** | — | Keeps one code base maintainable across 15 markets. Define the profiles and test each in CI. |

### 15. Plugin & Host Interface Layer

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `PLG-01` | WebAssembly Component Model | `P1` | **Not Implemented** | — | Only test-suite and CLI references exist in the vendored trees. No component runtime has been built or measured here. |
| `PLG-02` | Typed host interface definitions | `P1` | **Not Implemented** | — | Host functions are hand-written per subsystem. Pick the interface language (WIT or the existing C headers) and generate from it. |
| `PLG-03` | Host extension points | `P0-Launch` | **Partially Implemented** | `vendor/wasmer-next/lib/extension/` | wasmer-extension is in the vendored tree but has not been built, tested or measured in this lab. Needs per-tenant limits and a stable hook contract. |
| `PLG-04` | Embedding SDKs for more host languages | `P1` | **Partially Implemented** | `vendor/wasmer-next/lib/napi/`, `vendor/wasmer-next/lib/swift/` | Node and Swift bindings are in the vendored tree, untested here. Go, Java, .NET and Kotlin do not exist. |
| `PLG-05` | Plugin versioning and staged rollout | `P1` | **Not Implemented** | — | No rollout mechanism for customer code. |

### 16. GPU, Graphics & Device Interface

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `GPU-01` | WebGPU for guests | `P1` | **Partially Implemented** | `vendor/wasmer-next/lib/webgpu/` | wasmer-webgpu (wgpu and Dawn backends) is in the vendored tree but has not been built, tested or measured in this lab, and is not wired to worlds, checkpoints or the jail. |
| `GPU-02` | Neural-network inference interface | `P1` | **Not Implemented** | — | No inference interface exists (no wasi-nn or equivalent). ACC-02 covers host callouts only. |
| `GPU-03` | GPU sharing and isolation | `P0-Launch` | **Not Implemented** | — | No GPU isolation design. Required before any multi-tenant GPU use. |
| `GPU-04` | Shared model weights | `P1` | **Not Implemented** | — | ENG-03 and ENG-04 share guest memory, not GPU or weight memory. |
| `GPU-05` | GPU state in checkpoints | `P1` | **Not Implemented** | — | Checkpoints cover CPU state only. Define which GPU objects are saved and which are rebuilt. |
| `GPU-06` | Distributed inference scheduling | `P1` | **Not Implemented** | — | ACC-01 bridges to an external server on one node. No routing across machines. |
| `GPU-07` | Same GPU program in the browser | `P2` | **Partially Implemented** | `vendor/wasmer-next/lib/webgpu/js/` | Browser backend is in the vendored tree, untested here. Depends on ENG-22. |
| `GPU-08` | Windows, input, audio and video | `P2` | **Partially Implemented** | `vendor/wasmer-next/lib/gui/`, `vendor/wasmer-next/lib/media/` | wasmer-gui and the experimental wasmer-media are in the vendored tree, untested here. |
| `GPU-09` | GPU training from guests | `P1` | **Not Implemented** | — | The specification only covers CPU-side rollouts feeding external trainers. Needs GPU-01 or a tensor interface first. |
| `GPU-10` | Training data loader path | `P1` | **Not Implemented** | — | Depends on ENG-19 zero-copy buffers and GPU-09. |
| `GPU-11` | Training job checkpoint and resume | `P1` | **Not Implemented** | — | Depends on GPU-05 and CHK-16. |

### 17. Durable Events, Queues & Streams

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `EVT-01` | Durable timers and sleep | `P0-Launch` | **Not Implemented** | — | AGT-14 covers schedules that start work. Timers inside running code do not exist. |
| `EVT-02` | Durable queues | `P0-Launch` | **Not Implemented** | — | AGT-12 messaging is in-memory and partial. |
| `EVT-03` | Durable ordered streams | `P1` | **Not Implemented** | — | DET-05 records events for replay inside one world. There is no shared stream between worlds. |
| `EVT-04` | Replicated journal | `P0-Launch` | **Not Implemented** | — | Everything durable is on one local disk today. Needed by INF-16 and PAR-15. |
| `EVT-05` | Durable waits on outside events | `P1` | **Not Implemented** | — | AGT-15 human approval gates would be built on this. |
| `EVT-06` | State change and message in one step | `P1` | **Not Implemented** | — | AGT-17 records side effects after the fact. This makes the pair atomic. |
| `EVT-07` | Signals and queries | `P1` | **Not Implemented** | — | Not available in the SDK. |

### 18. AI App Generator & Preview-to-Edge Infrastructure (Track B)

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `APP-01` | <50 ms InstaBoot wake-from-sleep previews | `P0-Scale` | **Not Implemented** | — | Benchmark FastAPI/Reflex & PHP wake-from-checkpoint vs containers/Blaxel. |
| `APP-02` | Browser-to-Edge seamless promotion | `P1` | **Partially Implemented** | `vendor/wasmer-next/wlk/crates/vfs-web/` | Build end-to-end browser Wasm -> Edge deploy flow. |
| `APP-03` | In-sandbox HMR & file-watcher dev loop | `P0-Scale` | **Not Implemented** | — | Add virtual inotify/file-watch notifications on OverlayFs writes. |
| `APP-04` | Coupled App + Database undo/branching | `P0-Launch` | **Validated** | `benchmarks/omniworld/engine/src/main.rs`, `CoW VFS files + SQLite rewound together in 31.6 us` | Expose as prompt-checkpoint API for AI app builders. |
| `APP-05` | White-label multi-tenant preview routing & TLS | `P0-Scale` | **Not Implemented** | — | Add multi-tenant Host-header sandbox router. |
| `APP-06` | Turnkey WordPress / PHP / Laravel WASIX builder stack | `P1` | **Not Implemented** | — | Benchmark WASIX PHP + SQLite instant clone for WP AI builders. |
| `APP-07` | Builder OEM billing & revenue-share API | `P1` | **Not Implemented** | — | Emit per-app-id request & active-ms telemetry. |

### 19. AI Browsers, Crawlers & Web-Agent Infrastructure (Track C)

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `WEB-01` | High-density Wasm HTML/DOM-to-Markdown & A11y parser | `P1` | **Not Implemented** | — | Compile Rust html5ever/readability Wasm extractor benchmark. |
| `WEB-02` | Coupled Headless Browser + Wasmer Agent CoW Controller | `P1` | **Not Implemented** | — | Build CDP session state + Wasm memory coordinated snapshotter. |
| `WEB-03` | Per-sandbox residential proxy & cookie-jar isolation | `P1` | **Not Implemented** | `vendor/wasmer-next/wlk/crates/vnet/` | Add per-sandbox SOCKS5/HTTP CONNECT upstream policy in vnet. |
| `WEB-04` | Deterministic Web Time-Machine HTTP/DOM cassettes | `P1` | **Not Implemented** | — | Build HTTP/DOM cassette recorder & branchable Wasm replay server. |
| `WEB-05` | JavaScript and DOM execution in the sandbox | `P1` | **Not Implemented** | — | WEB-01 parses HTML only. LNG-12 JavaScript is partial. |
| `WEB-06` | In-page agent and extension sandbox | `P2` | **Not Implemented** | — | Depends on ENG-22. |

### 20. GPU Inference Bridge & Hardware Acceleration

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `ACC-01` | High-throughput vLLM / SGLang continuous-batching bridge | `P0-Scale` | **Implemented** | `benchmarks/wlk/inference_bridge.py`, `vendor/wasmer-next/lib/inference-bridge/`, `records/ACC-01/02-experiment-and-benchmark.json` | Measured only on a local stand-in server. Real vLLM, SGLang and GPUs, Linux and TLS are not tested. A plain client behind a semaphore had 3.6% more throughput and used less memory at 30,000 worlds; the bridge made 15 times fewer HTTP calls. No Python SDK binding, token usage counts, reasoning text or routing across servers. |
| `ACC-02` | Host-accelerated tensor/ONNX/embedding callouts | `P1` | **Not Implemented** | — | Add gated host tensor/embedding inference import. |
| `ACC-03` | Co-located GPU-node CPU governor (wasmer-rolloutd) | `P0-Scale` | **Implemented** | `benchmarks/wlk/cpu_governor.py`, `vendor/wasmer-next/wlk/crates/cpu-governor/Cargo.toml`, `vendor/wasmer-next/wlk/crates/cpu-governor/examples/governor_bench.rs` | Real NCCL and GPU driver starvation is not measured: there is no GPU here, and GPU discovery is tested on fixtures only. In a 4-CPU guest the reserved workload kept 99% of its speed beside a busy pool (42% unprotected), but nice 19 and cpu.weight=1 did the same and cost the pool less. Not measured: hyper-thread and cache interference, NUMA, a physical Linux host. Not built: PoolAdmission's limit is fixed at construction, so a running pool cannot follow the changing world count by itself; per-node memory (cpuset.mems), a parent's memory.max, and cache-domain (L3) grouping are not considered. Default reserves are starting points, not tuned. |
| `ACC-04` | ARM64 NEON / Apple AMX & x86 AVX-512 SIMD pass-through | `P1` | **Partially Implemented** | `vendor/wasmer-engine/lib/compiler-cranelift/`, `ARM64 NEON 128-bit SIMD validated in Forge-1M` | Benchmark x86_64 AVX2/AVX-512 codegen on Linux. |
| `ACC-05` | RDMA / NVMe-oF fast remote checkpoint streaming | `P2` | **Not Implemented** | — | Evaluate zero-copy network transfer for CHK-16. |

### 21. Workflow Execution (layer over sections 7, 14 and 17)

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `WFL-01` | Workflows as ordinary code | `P1` | **Not Implemented** | — | Built from AGT-02, AGT-04 and EVT-01. None of the three is validated. |
| `WFL-02` | Declarative workflow definitions | `P2` | **Not Implemented** | — | No definition format. |
| `WFL-03` | Retry, timeout and backoff policy | `P1` | **Not Implemented** | — | RL-09 handles infrastructure faults for rollouts only. |
| `WFL-04` | Workflow versions side by side | `P1` | **Not Implemented** | — | AGT-24 covers migrating a live world. This covers running both versions. |
| `WFL-05` | Child workflows and fan-out | `P1` | **Not Implemented** | — | CHK-08 branching gives the mechanism. No workflow-level API. |
| `WFL-06` | Run search and inspection | `P1` | **Not Implemented** | — | Depends on AGT-20 and CTL-04. |
| `WFL-07` | Connector library | `P2` | **Not Implemented** | — | None exist. Each connector must go through SEC-17 and AGT-22. |
| `WFL-08` | Migration adapters | `P2` | **Not Implemented** | — | INT-14 and INT-15 cover agent frameworks only. |

### 22. Real-Time Data Processing (layer over sections 5, 8 and 17)

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `STR-01` | Stream source and sink connectors | `P1` | **Not Implemented** | — | No connectors. LNG-24 database wire drivers are also unbuilt. |
| `STR-02` | Windowed keyed state | `P1` | **Not Implemented** | — | CHK-14 incremental checkpoints give the storage. No stream state API. |
| `STR-03` | Event time and watermarks | `P1` | **Not Implemented** | — | DET-01 virtual clocks exist. No watermark logic. |
| `STR-04` | Exactly-once stream processing | `P1` | **Not Implemented** | — | Depends on EVT-06. |
| `STR-05` | Sandboxed functions inside data engines | `P1` | **Not Implemented** | — | ENG-19 and LNG-19 (columnar data) are needed first. |
| `STR-06` | Change-data-capture ingestion | `P2` | **Not Implemented** | — | No ingestion path. |

### 23. Synthetic Data Generation & Verification (layer over sections 4, 5 and 6)

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `SYN-01` | Generation pipeline | `P1` | **Not Implemented** | — | PAR-01 and RL-05 give the parallelism. No pipeline API. |
| `SYN-02` | Verifier plug-ins with accept and reject records | `P0-Launch` | **Not Implemented** | — | PAR-04 and LNG-07 verify batches. There is no common verifier contract or stored verdict. |
| `SYN-03` | Dataset export | `P1` | **Not Implemented** | — | RL-19 covers trajectories only and is unbuilt. |
| `SYN-04` | Provenance per sample | `P1` | **Not Implemented** | — | DET-09 and SEC-21 supply the fingerprint and receipt. Nothing ties them to a sample. |
| `SYN-05` | Duplicate and diversity scoring | `P2` | **Not Implemented** | — | None. |
| `SYN-06` | Quality scoring with judge models | `P1` | **Not Implemented** | — | Depends on ACC-02 or GPU-02. |
| `SYN-07` | Personal data and licence filters | `P1` | **Not Implemented** | — | SEC-20 covers prompt-injection filtering only. |

### 24. Embedded Systems & Local AI

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `EMB-01` | Small-footprint runtime build | `P1` | **Not Implemented** | — | No size target or measurement. Depends on CTL-08. |
| `EMB-02` | Interpreter tier for platforms that forbid JIT | `P1` | **Not Implemented** | — | The engine has a V8 backend feature flag, untested here. No interpreter has been built or measured. ENG-07 precompiled artifacts may cover some devices. |
| `EMB-03` | Microcontroller and RTOS targets | `P2` | **Not Implemented** | — | ENG-13 covers desktop and server systems only. |
| `EMB-04` | Fixed memory budget | `P1` | **Not Implemented** | — | RT-03 preallocates for latency, not for a fixed total. |
| `EMB-05` | Signed over-the-air updates with rollback | `P1` | **Not Implemented** | — | Depends on SEC-15 artifact signing, unbuilt. |
| `EMB-06` | Offline operation and sync | `P2` | **Not Implemented** | — | CHK-13 and CHK-16 give persistence and transfer. No sync protocol. |
| `EMB-07` | On-device model inference | `P1` | **Not Implemented** | — | Depends on GPU-02. |
| `EMB-08` | Mobile app embedding | `P1` | **Partially Implemented** | `vendor/wasmer-next/lib/swift/` | Swift bindings for macOS are in the vendored tree, untested here. No iOS or Android build. |
| `EMB-09` | Hardware input and output | `P2` | **Not Implemented** | — | None. |
| `EMB-10` | Power-aware scheduling | `P2` | **Not Implemented** | — | None. |

### 25. Gaming & Interactive Execution

| ID | Capability | Tier | Status | Code Locations / Evidence | Open Gap to Close |
| --- | --- | --- | --- | --- | --- |
| `GAM-01` | Frame-paced execution | `P2` | **Not Implemented** | — | RT-02 measures tail latency for requests, not frames. |
| `GAM-02` | Console and mobile targets | `P2` | **Not Implemented** | — | Depends on EMB-02. |
| `GAM-03` | Sandboxed mods and user content | `P2` | **Not Implemented** | — | The sandbox exists (section 10). No game-facing API. |
| `GAM-04` | Rollback netcode from snapshots | `P2` | **Not Implemented** | — | CHK-07 and CHK-09 measure microsecond rewinds on CPython worlds. Not tried on a game. |
| `GAM-05` | Hot reload that keeps state | `P2` | **Not Implemented** | — | Depends on AGT-24. |
| `GAM-06` | Asset streaming | `P2` | **Not Implemented** | — | ENG-19 host views are the starting point. |
| `GAM-07` | Identical simulation on every platform | `P2` | **Not Implemented** | — | DET-12 numerical determinism is partial. |
| `GAM-08` | Game engine integrations | `P2` | **Not Implemented** | — | None. |

