#!/usr/bin/env python3
"""
Seeds `knowledge-base/data/capabilities.json` with ALL 276 capabilities
(all 220 original rows from Sections 1-13 + 56 added rows across Sections 1-13 & 18-20, zero features cut)
and all 18 flagship benchmarks, mapped directly against `vendor/wasmer-engine`, `vendor/wasmer-next`, and `benchmarks/`.
"""

import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "knowledge-base" / "data" / "capabilities.json"


def mk(cid, sec, title, desc, prio, tier, status, locs, evid, gaps):
    return {
        "id": cid,
        "section": sec,
        "title": title,
        "description": desc,
        "priority": prio,
        "tier": tier,
        "status": status,
        "code_locations": locs,
        "evidence": evid,
        "gaps": gaps,
    }


S1 = "1. Core Execution Engine"
S2 = "2. Checkpointing & Time-Travel Engine"
S3 = "3. Language & Library Compatibility"
S4 = "4. Deterministic Execution & Virtual Environment"
S5 = "5. Parallel & Distributed Execution"
S6 = "6. Reinforcement Learning Infrastructure"
S7 = "7. Long-Horizon Agent Infrastructure"
S8 = "8. Real-Time Execution Infrastructure"
S9 = "9. Financial, Trading & HFT Infrastructure"
S10 = "10. Security & Isolation"
S11 = "11. Developer SDKs & APIs"
S12 = "12. Ecosystem Integrations"
S13 = "13. Production Infrastructure & Commercialization"
S18 = "18. AI App Generator & Preview-to-Edge Infrastructure (Track B)"
S19 = "19. AI Browsers, Crawlers & Web-Agent Infrastructure (Track C)"
S20 = "20. GPU Inference Bridge & Hardware Acceleration"

CAPS = [
    # --- SECTION 1: ENG-01..22 ---
    mk("ENG-01", S1, "Dynamic memory allocation", "Remove unnecessary virtual memory reservations for bounded workloads.", "P0", "P0-Launch", "Validated", ["vendor/wasmer-engine/lib/vm/src/memory.rs"], ["benchmarks/forge-1m/results/verification_summary.json"], "Auto-select Dynamic style by default in C/Python SDKs for bounded <=64 MiB modules."),
    mk("ENG-02", S1, "Lightweight instances", "Reduce memory overhead per execution environment.", "P0", "P0-Launch", "Partially Implemented", ["vendor/wasmer-engine/lib/vm/src/instance/allocator.rs"], ["benchmarks/forge-1m (8.9 KiB/world compiled, 3.1 MB eager CPython)"], "Pair with ENG-15 shared function/table metadata for large 26k-fn modules."),
    mk("ENG-03", S1, "Shared runtime memory", "Share unchanged runtime and library memory across environments.", "P0", "P0-Launch", "Validated", ["vendor/wasmer-next/lib/wasix/exec/src/base.rs", "benchmarks/omniworld/engine/src/py_vm.rs"], ["benchmarks/omniworld/results/wasmer8_omniworld_results.json"], "Unify macOS Mach CoW and Linux sealed memfd under one Engine Tunable."),
    mk("ENG-04", S1, "Hardware Copy-on-Write", "Copy memory pages only when environments modify them.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs", "vendor/wasmer-next/lib/wasix/exec/src/base.rs"], ["OmniWorld Stage 2B (0.6-7.9 KB/world on macOS)"], "Complete Linux UFFDIO_WP / memfd dirty-page CoW parity (CHK-12)."),
    mk("ENG-05", S1, "Fast initialization", "Optimize cold and warm environment startup.", "P0", "P0-Launch", "Validated", ["vendor/wasmer-engine/lib/compiler/src/engine/artifact.rs"], ["bench1_batch_stragglers.json (0.12 ms median)", "OmniWorld Stage 1 (8.33 ms CPython Mach-O load)"], "Add pre-frozen Wizer disk snapshots (ENG-08) for <3 ms cold Python CLI startup."),
    mk("ENG-06", S1, "Compiler optimization", "Evaluate Cranelift, LLVM and Singlepass defaults by workload.", "P0", "P0-Launch", "Needs Fixing", ["vendor/wasmer-next/lib/cli/src/"], ["bench2_real_python_cliff.json (Cranelift 7.7x faster than Singlepass)"], "Fix wasmer-next CLI fallback so Cranelift is prioritized ahead of Singlepass."),
    mk("ENG-07", S1, "Precompiled artifacts", "Load compiled applications without recompiling them.", "P0", "P0-Launch", "Validated", ["vendor/wasmer-engine/lib/compiler/src/engine/artifact.rs"], ["PR #196 (17118add9a): 8.33 ms warm deserialize_from_file"], "Wrap in multi-process content-addressed disk cache (ENG-20)."),
    mk("ENG-08", S1, "Pre-initialized runtime images", "Start Python and other runtimes with libraries already loaded.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["In-memory golden master snapshot working"], "Persist pre-warmed Python+numpy/pandas/sklearn heap images to disk (.wasmu + mem image)."),
    mk("ENG-09", S1, "Dynamic linking", "Support dynamically loaded native libraries and their dependencies.", "P0", "P0-Launch", "Implemented", ["vendor/wasmer-next/lib/wasix/exec/src/dynamic.rs", "vendor/wasmer-next/lib/wasix/exec/src/abi.rs"], ["bench2_real_python_cliff.json (numpy 2.5.1, scipy 1.18, sklearn 1.8)"], "Extend checkpointing across dlopen side-modules (CHK-04)."),
    mk("ENG-10", S1, "Instance pooling", "Reuse execution instances across independent environments.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["ThreadWorldPool (32,768 worlds across 16 warm executors)"], "Package into reusable wasmer-rl Rust & Python SDK crate."),
    mk("ENG-11", S1, "Multithreading", "Support threaded applications and numerical libraries.", "P1", "P1", "Implemented", ["vendor/wasmer-next/lib/wasix/exec/src/thread.rs"], ["bench2 live threaded HTTP+SQLite web app (110.4 ms)"], "Add barrier quiescence for multi-threaded CoW checkpointing (CHK-22)."),
    mk("ENG-12", S1, "SIMD optimization", "Accelerate numerical calculations, simulations and data processing.", "P1", "P1", "Validated", ["vendor/wasmer-engine/lib/compiler-cranelift/"], ["Forge-1M Cranelift 128-bit SIMD (159,908 eps/s, 33.7x over Singlepass)"], "Benchmark NumPy/OpenBLAS WASIX SIMD kernels vs native BLAS."),
    mk("ENG-13", S1, "Cross-platform execution", "Support Linux x86-64, Linux ARM64 and macOS ARM64.", "P0", "P0-Launch", "Implemented", ["vendor/wasmer-engine/lib/vm/"], ["macOS arm64 validated; Linux sys backend present in repo"], "Run full OmniWorld + RL Bench validation suite on Linux x86_64 and arm64 hosts."),
    mk("ENG-14", S1, "Memory reclamation", "Efficiently release unused memory and execution resources.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["CowMemBuffer::drop mach_vm_deallocate verified on 32,768 worlds"], "Fix StoreObjects append-only Vec retention (ENG-16)."),
    mk("ENG-15", S1, "Decoupled code/table sharing (World-Slot Multiplexing)", "Share immutable VMCallerCheckedAnyfunc & table metadata across worlds.", "P0", "P0-Launch", "Partially Implemented", ["vendor/wasmer-engine/lib/vm/src/instance/mod.rs", "benchmarks/omniworld/engine/src/main.rs"], ["Stage 2B 16-executor CoW multiplexer"], "Move world-slot multiplexing directly into wasmer-engine / wlk-checkpoint."),
    mk("ENG-16", S1, "StoreObjects freelist & dynamic table budgets", "Recycle dropped Store handles and remove hardcoded 1M max_table_elements ceiling.", "P0", "P0-Launch", "Needs Fixing", ["vendor/wasmer-engine/lib/vm/src/store.rs"], ["EC-02 & EC-03 documented"], "Implement generational freelist in StoreObjects and configurable max_table_elements."),
    mk("ENG-17", S1, "Deterministic instruction-fuel metering", "Low-overhead Cranelift basic-block fuel counter (<5% overhead).", "P0", "P0-Launch", "Partially Implemented", ["vendor/wasmer-engine/lib/middlewares/src/metering.rs"], ["bench3 deterministic step-budget grading (0.0% score flips)"], "Optimize block-level Cranelift fuel emission without atomic contention."),
    mk("ENG-18", S1, "Tiered compilation (Cranelift -> LLVM)", "Start fast with Cranelift/cached artifacts and hot-promote loops to LLVM.", "P1", "P1", "Not Implemented", ["vendor/wasmer-engine/lib/compiler-cranelift/", "vendor/wasmer-engine/lib/compiler-llvm/"], [], "Design background function hot-swap trampoline."),
    mk("ENG-19", S1, "Zero-copy Host-Guest Arrow / DLPack buffers", "Pass large arrays/tensors across host-guest boundary without serialization.", "P0", "P0-Scale", "Not Implemented", [], [], "Build pinned host-guest shared-memory view API."),
    mk("ENG-20", S1, "Content-addressed multi-process artifact cache", "Lock-free disk cache for precompiled .wasmu Mach-O/ELF files.", "P0", "P0-Scale", "Partially Implemented", ["vendor/wasmer-engine/lib/cache/", "vendor/wasmer-next/lib/module-cache/"], ["PR #196 deserialize_from_file"], "Add multi-process lock-free eviction and version key."),
    mk("ENG-21", S1, "64-bit WebAssembly (Memory64)", "Support single analytics/compiler sandboxes requiring >4 GiB RAM.", "P2", "P2", "Partially Implemented", ["vendor/wasmer-engine/lib/types/src/features.rs"], [], "Validate Memory64 codegen and WASIX pointer widths."),
    mk("ENG-22", S1, "Isomorphic Browser + Server execution", "Run identical WASIX binaries in browser Wasm and server/Edge Wasmer 8.", "P1", "P1", "Partially Implemented", ["vendor/wasmer-next/wlk/crates/vfs-web/", "vendor/wasmer-next/wlk/crates/vnet-web/"], [], "End-to-end browser-to-Edge live handoff benchmark."),

    # --- SECTION 2: CHK-01..26 ---
    mk("CHK-01", S2, "Complete memory snapshots", "Save the entire application's memory state.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["85.7 us CoW snapshot of 22 MiB CPython+SQLite"], "Promote into vendor/wasmer-next/wlk/crates/checkpoint."),
    mk("CHK-02", S2, "Internal mutable globals", "Save and restore internal Wasm variables without modifying binaries.", "P0", "P0-Launch", "Needs Fixing", ["vendor/wasmer-engine/lib/vm/src/store.rs", "vendor/wasmer-engine/lib/engine/src/entities/instance.rs"], ["EC-05: python313.wasm required exporting #24/#215"], "PR #1 target: expose Instance internal mutable global snapshot/restore API."),
    mk("CHK-03", S2, "Function table snapshots", "Preserve function references and dynamically linked calls.", "P0", "P0-Launch", "Not Implemented", ["vendor/wasmer-engine/lib/vm/src/table.rs"], [], "Add VMTable snapshot & restoration for grown indirect function tables."),
    mk("CHK-04", S2, "Multi-instance checkpointing", "Snapshot Python and all dynamically loaded libraries together.", "P0", "P0-Launch", "Not Implemented", ["vendor/wasmer-next/lib/wasix/exec/src/dynamic.rs"], [], "Snapshot main Instance + all dlopen side-module Instances atomically."),
    mk("CHK-05", S2, "Filesystem snapshots", "Preserve files, directories and pending changes.", "P0", "P0-Launch", "Validated", ["vendor/wasmer-next/wlk/crates/vfs-overlay/", "benchmarks/omniworld/engine/src/py_vm.rs"], ["OmniWorld CoW VFS hedges.json + audit.jsonl rewind"], "Wire wlk-vfs-overlay snapshot handles into wlk-checkpoint."),
    mk("CHK-06", S2, "File descriptor restoration", "Preserve open files and supported resource handles.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs", "vendor/wasmer-next/wlk/crates/kernel/"], ["OpenFd offset/flags restored in py_vm.rs"], "Port full FD table restoration into wlk-kernel."),
    mk("CHK-07", S2, "Instant reset", "Restore an environment to its initial state.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs", "benchmarks/forge-1m/"], ["31.6 us Python+SQLite reset; <1 us compiled reset"], "Expose as world.reset() in unified SDK."),
    mk("CHK-08", S2, "Environment branching", "Duplicate an existing environment into independent copies.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["231,556 CoW Python+SQLite worlds/sec; 256-way branch in 63.2 us compiled"], "Extend to unmodified dlopen numpy/pandas/sklearn packages."),
    mk("CHK-09", S2, "Environment rewind", "Restore an earlier execution state.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["31.58 us p50 / 101.33 us p99 over 1,000 live SQLite+Python rewinds"], "Port to Linux UFFDIO_WP / memfd (CHK-12)."),
    mk("CHK-10", S2, "Recursive branching", "Support branches that create additional branches.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["Stage 3B Depth 8 nested live snapshots (6,502 branches/s)"], "Validate Depth 12-16 with pandas + fitted scikit-learn models."),
    mk("CHK-11", S2, "Dirty-page tracking", "Identify and restore only modified memory pages.", "P0", "P0-Launch", "Partially Implemented", ["vendor/wasmer-next/lib/wasix/exec/src/pagemap.rs"], ["Linux /proc/self/pagemap reader implemented in wasix/exec"], "Add soft-dirty / UFFDIO_WP write-protect fast reset loop."),
    mk("CHK-12", S2, "Linux-native CoW", "Implement efficient checkpointing on production Linux infrastructure.", "P0", "P0-Launch", "Partially Implemented", ["vendor/wasmer-next/lib/wasix/exec/src/base.rs", "vendor/wasmer-next/lib/wasix/exec/src/memory_image.rs"], ["Linux sealed memfd Base implemented"], "Benchmark and tune <30 us turn-boundary CoW rewind on Linux x86_64/arm64."),
    mk("CHK-13", S2, "Persistent checkpoints", "Save environments to disk or object storage.", "P1", "P1", "Not Implemented", ["vendor/wasmer-next/wlk/crates/checkpoint/src/lib.rs"], [], "Serialize memory + globals + VFS overlay + FDs to portable archive."),
    mk("CHK-14", S2, "Incremental checkpoints", "Store only changes since the previous checkpoint.", "P1", "P1", "Not Implemented", [], [], "Emit sparse dirty-page delta frames relative to parent snapshot."),
    mk("CHK-15", S2, "Checkpoint compression", "Reduce storage and network transfer costs.", "P1", "P1", "Not Implemented", [], [], "Add zstd / LZ4 streaming compression over sparse page runs."),
    mk("CHK-16", S2, "Cross-machine restoration", "Move supported environments between compatible machines.", "P1", "P1", "Not Implemented", [], [], "Restore serialized checkpoint onto compatible CPU/ABI worker node."),
    mk("CHK-17", S2, "Network snapshots", "Preserve virtual connections and pending messages.", "P1", "P1", "Not Implemented", ["vendor/wasmer-next/wlk/crates/vnet-switch/"], [], "Snapshot in-flight virtual TCP/UDP ring buffers in wlk-vnet-switch."),
    mk("CHK-18", S2, "Multi-environment snapshots", "Save and restore entire interconnected systems consistently.", "P1", "P1", "Not Implemented", ["vendor/wasmer-next/wlk/crates/vnet-switch/"], [], "Coordinated barrier checkpoint across N sandboxes + virtual switch."),
    mk("CHK-19", S2, "Snapshot versioning", "Manage compatibility between runtime and application versions.", "P1", "P1", "Not Implemented", [], [], "Embed engine + artifact + ABI fingerprint header in checkpoint format."),
    mk("CHK-20", S2, "Mid-execution checkpointing", "Snapshot applications beyond safe execution boundaries.", "P2", "P2", "Partially Implemented", ["vendor/wasmer-next/lib/wasix/exec/src/asyncify.rs", "vendor/wasmer-next/lib/wasix/exec/src/fork.rs"], ["stack_save / stack_restore & asyncify unwind exist in wasix/exec"], "Unify asyncify stack snapshots with CoW memory checkpoints."),
    mk("CHK-21", S2, "File-backed SQLite / DuckDB WAL CoW safety", "Preserve file-backed DB WAL and lock states cleanly across branches.", "P0", "P0-Scale", "Not Implemented", [], [], "Test multi-file SQLite WAL + DuckDB storage over OverlayFs branches."),
    mk("CHK-22", S2, "Multi-thread barrier quiescence", "Park guest worker threads safely before snapshot/rewind.", "P1", "P1", "Not Implemented", ["vendor/wasmer-next/lib/wasix/exec/src/thread.rs"], [], "Add cooperative safepoint barrier for spawned guest threads."),
    mk("CHK-23", S2, "Content-addressed checkpoint DAG store", "Deduplicate 4KB/16KB chunks across 100k+ saved world snapshots.", "P1", "P1", "Not Implemented", [], [], "Build Blake3 chunk-deduped local/S3 snapshot store."),
    mk("CHK-24", S2, "Controlled post-fork entropy re-seeding", "Support deterministic replay (reseed=False) and stochastic MCTS (reseed=True).", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["fork_world(snap, seed_mix) verified"], "Expose explicit ForkEntropyPolicy enum in public SDK."),
    mk("CHK-25", S2, "Time-travel state diff inspector", "Diff two branched worlds (SQLite rows, Python vars, VFS files).", "P1", "P1", "Not Implemented", [], [], "Build world.diff(snap_a, snap_b) CLI & JSON inspector."),
    mk("CHK-26", S2, "Ephemeral token & socket scrubbing on restore", "Scrub expired external leases/tokens when waking persistent snapshots.", "P1", "P1", "Not Implemented", [], [], "Add pre-save / post-restore sanitize hooks."),

    # --- SECTION 3: LNG-01..25 ---
    mk("LNG-01", S3, "Python", "CPython 3.13 and standard library.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/", "benchmarks/rl-bench/"], ["CPython 3.13.15 (1,818 stdlib files) validated"], "Keep updated with CPython 3.13/3.14 point releases."),
    mk("LNG-02", S3, "Numerical computing", "NumPy, SciPy.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench2_real_python_cliff.py"], ["numpy 2.5.1 & scipy 1.18.0 validated on 51 MiB CSV (631 ms)"], "Validate unmodified live CoW branching with NumPy/SciPy loaded."),
    mk("LNG-03", S3, "Data processing", "pandas, DuckDB.", "P0", "P0-Launch", "Not Implemented", [], [], "Build/verify WASIX pandas & DuckDB wheels and test DataFrame branching."),
    mk("LNG-04", S3, "Machine learning", "scikit-learn.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench2_real_python_cliff.py"], ["scikit-learn 1.8.0 LogisticRegression validated (3,198 ms Cranelift)"], "Validate partial_fit Cython model branching & rewind in ChronoLab."),
    mk("LNG-05", S3, "Databases", "SQLite, SQLAlchemy.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/omniworld_core.py"], ["SQLite 3.53.3 uncommitted tx branching validated"], "Package and verify SQLAlchemy 2.x on WASIX Python."),
    mk("LNG-06", S3, "Data validation", "Pydantic, pydantic-core.", "P0", "P0-Launch", "Not Implemented", [], [], "Cross-compile pydantic-core Rust PyO3 wheel to WASIX."),
    mk("LNG-07", S3, "Mathematical verification", "SymPy.", "P0", "P0-Launch", "Not Implemented", [], [], "Bundle pure-Python SymPy + mpmath in warm RLVR math grader image."),
    mk("LNG-08", S3, "Testing", "pytest, Hypothesis.", "P0", "P0-Launch", "Not Implemented", [], [], "Bundle pytest + Hypothesis into standard RLVR coding image."),
    mk("LNG-09", S3, "Web applications", "FastAPI, Starlette, supported ASGI execution.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/rl-bench/bench2_real_python_cliff.py"], ["HTTPServer + SQLite threaded app validated (110.4 ms)"], "Verify FastAPI + Starlette + pydantic-core + ASGI bridge (LNG-21)."),
    mk("LNG-10", S3, "Serialization", "orjson, standard JSON, binary serialization.", "P1", "P1", "Partially Implemented", [], ["stdlib json/struct validated"], "Compile Rust orjson/msgpack WASIX wheels."),
    mk("LNG-11", S3, "Code analysis", "Tree-sitter, regex.", "P1", "P1", "Not Implemented", [], [], "Compile C regex and tree-sitter grammar wheels to WASIX."),
    mk("LNG-12", S3, "JavaScript/TypeScript", "Node.js, QuickJS.", "P1", "P1", "Partially Implemented", [], ["QuickJS / WinterJS WASIX packages exist in ecosystem"], "Add JS/TS grading & branching benchmark to unified suite."),
    mk("LNG-13", S3, "Systems languages", "C, C++, Rust.", "P0", "P0-Launch", "Validated", ["benchmarks/forge-1m/guest/forge_arm.c", "benchmarks/rl-bench/bench4_locked_servers_and_crashes.py"], ["Clang wasm32 SIMD C/C++ & Rust guests validated"], "Bundle in-sandbox Wasm clang/lld for compile-and-grade coding RLVR."),
    mk("LNG-14", S3, "Additional runtimes", "Go, Lua and PHP.", "P2", "P2", "Partially Implemented", [], ["WASIX PHP 8.x exists in Wasmer registry"], "Benchmark PHP/WordPress & Lua CoW branching."),
    mk("LNG-15", S3, "Package distribution", "Precompiled WASIX wheels through Anybuild and Registry.", "P0", "P0-Scale", "Partially Implemented", ["vendor/wasmer-next/lib/package/"], [], "Publish curated RL/Data Science WASIX wheel bundle."),
    mk("LNG-16", S3, "Dependency compatibility", "Automated testing of complete dependency trees.", "P0", "P0-Scale", "Not Implemented", [], [], "Build automated top-50 RL requirements.txt smoke matrix."),
    mk("LNG-17", S3, "Unmodified package branching", "Snapshot standard packages without binary patching.", "P0", "P0-Launch", "Needs Fixing", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["Currently requires 2-global export patch on python313.wasm"], "Close via PR #1 (CHK-02) + dlopen checkpointing (CHK-04)."),
    mk("LNG-18", S3, "Automated Anybuild PyPI-to-WASIX wheel farm", "Compile customer requirements.txt C/Cython/Fortran/PyO3 wheels into pip index.", "P0", "P0-Scale", "Not Implemented", [], [], "Build automated PyO3/Cython/CMake WASIX cross-build pipeline."),
    mk("LNG-19", S3, "Columnar dataframes (Polars, PyArrow)", "Polars and PyArrow WASIX support.", "P1", "P1", "Not Implemented", [], [], "Port Rust Polars PyO3 ABI to WASIX."),
    mk("LNG-20", S3, "Python HTTP & async client stack", "httpx, requests, urllib3, aiohttp, websockets + TLS.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/rl-bench/bench2_real_python_cliff.py"], ["urllib.request over loopback validated"], "Verify httpx/aiohttp + TLS over virtual and egress sockets."),
    mk("LNG-21", S3, "Zero-socket in-memory ASGI / WSGI bridge", "Call FastAPI/Flask endpoints via shared memory (<20 us/turn).", "P0", "P0-Launch", "Not Implemented", [], [], "Build direct Python ASGI host-call harness skipping TCP stack."),
    mk("LNG-22", S3, "Enterprise Office, PDF & HTML libraries", "openpyxl, pypdf, python-docx, Pillow, lxml, BeautifulSoup4.", "P1", "P1", "Not Implemented", [], [], "Verify pure-Python + C-ext document wheels for finance/consulting gyms."),
    mk("LNG-23", S3, "Pure-WASIX POSIX shell & coding CLI bundle", "dash/brush + git, ripgrep, jq, sed, awk, patch, diff, tar in WASIX.", "P0", "P0-Launch", "Not Implemented", [], [], "Assemble pure-WASIX CLI toolbelt for bash-using SWE/coding agents."),
    mk("LNG-24", S3, "External DB wire drivers", "psycopg, redis-py, MySQL wire clients.", "P1", "P1", "Not Implemented", [], [], "Test pure-Python pg8000/psycopg & redis-py over wlk-vnet."),
    mk("LNG-25", S3, "Compiled SIMD physics & robotics engines", "MuJoCo-C, Box2D, Rapier3D compiled to SIMD Wasm.", "P1", "P1", "Partially Implemented", ["benchmarks/forge-1m/guest/forge_arm.c"], ["7-DOF Franka Panda contact-physics guest validated at 1M scale"], "Compile full MuJoCo C engine to SIMD Wasm with sub-us branching."),

    # --- SECTION 4: DET-01..12 ---
    mk("DET-01", S4, "Virtual clocks", "Reproduce time-dependent behavior.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["Deterministic clock_time_get verified across 1,000-turn replay"], "Integrate configurable clock step policy into wlk-kernel."),
    mk("DET-02", S4, "Seeded randomness", "Reproduce randomized environment outcomes.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs", "benchmarks/forge-1m/"], ["SplitMix64 WASI random_get + 1M bit-exact hash parity"], "Expose per-world RNG seed in unified SDK."),
    mk("DET-03", S4, "RNG state restoration", "Preserve randomness across snapshots and branches.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["Kernel PRNG + Python Mersenne Twister restored bit-for-bit"], "Include NumPy PCG64 BitGenerator state test in ChronoLab."),
    mk("DET-04", S4, "Deterministic replay", "Reproduce previous execution using recorded actions.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["1,000 verified turns, 5 matching state fingerprints (INF-09a)"], "Extend replay verification across multi-sandbox virtual networks."),
    mk("DET-05", S4, "Event recording", "Record inputs, outputs and state changes.", "P1", "P1", "Partially Implemented", ["vendor/wasmer-next/wlk/crates/record/", "vendor/wasmer-next/wlk/crates/trace/"], ["wlk-record and wlk-trace crates present"], "Wire compact binary trajectory & syscall event log export."),
    mk("DET-06", S4, "Virtual filesystem", "Isolate application files and support overlays.", "P0", "P0-Launch", "Validated", ["vendor/wasmer-next/wlk/crates/vfs-overlay/", "benchmarks/omniworld/engine/src/py_vm.rs"], ["Shared 1,819-file RAM base FS + per-world CoW overlay"], "Benchmark large multi-thousand-file repo overlays."),
    mk("DET-07", S4, "Virtual networking", "Connect environments without requiring host ports.", "P1", "P1", "Implemented", ["vendor/wasmer-next/wlk/crates/vnet-switch/"], ["wlk-vnet-switch in-memory network crate present"], "Benchmark 1,024+ sandboxes communicating over wlk-vnet-switch."),
    mk("DET-08", S4, "Network event replay", "Reproduce recorded network interactions.", "P1", "P1", "Not Implemented", ["vendor/wasmer-next/wlk/crates/record/"], [], "Record and replay virtual socket packet streams deterministically."),
    mk("DET-09", S4, "State fingerprinting", "Verify that restored environments match their original state.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/omniworld_core.py"], ["SHA-256 state_fingerprint() across SQLite+gen+VFS"], "Add engine-level fast Blake3 dirty-page memory hasher."),
    mk("DET-10", S4, "Deterministic scheduling", "Control supported concurrency behavior for reproducibility.", "P1", "P1", "Partially Implemented", ["vendor/wasmer-next/lib/wasix/exec/src/cooperative.rs"], ["Cooperative scheduler foundation in wasix/exec"], "Enforce deterministic thread turn quanta when deterministic mode is on."),
    mk("DET-11", S4, "Host callback recording", "Record external host interactions for supported replay.", "P1", "P1", "Not Implemented", [], [], "Record external_lookup / host tool return payloads into replay tape."),
    mk("DET-12", S4, "Controlled numerical determinism", "Define reproducibility guarantees across architectures and libraries.", "P1", "P1", "Partially Implemented", ["benchmarks/forge-1m/"], ["100% bit-identical hashes between Wasmer 7 & Wasmer 8 on arm64"], "Document NaN canonicalization and BLAS thread-reduction determinism."),

    # --- SECTION 5: PAR-01..15 ---
    mk("PAR-01", S5, "Parallel sandbox execution", "Run independent workloads simultaneously.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench1_batch_stragglers.py"], ["4,096 fresh sandboxes in 305.2 ms across 16 cores"], "Expose in unified WorldPool SDK."),
    mk("PAR-02", S5, "Vectorized environments", "Execute groups of RL environments together.", "P0", "P0-Launch", "Validated", ["benchmarks/forge-1m/", "benchmarks/omniworld/"], ["1M robotic arms @ 159,908 eps/s; 32,768 Python+SQLite worlds"], "Wrap in Gymnasium VectorEnv Python interface."),
    mk("PAR-03", S5, "Batch stepping", "Execute thousands of environment actions through one API.", "P0", "P0-Launch", "Validated", ["benchmarks/forge-1m/src_shared/forge_runner.rs", "benchmarks/omniworld/engine/src/main.rs"], ["Batch stepping verified across 16 threads"], "Expose zero-copy batch action/obs tensors in PyO3."),
    mk("PAR-04", S5, "Batch verification", "Grade large groups of AI-generated outputs.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench3_stability_and_cheating.py", "benchmarks/rl-bench/bench4_locked_servers_and_crashes.py"], ["1,000 reward programs graded in 27.1 ms (150 crashes isolated)"], "Add Python/SQL/JS polyglot batch grader API."),
    mk("PAR-05", S5, "Shared-memory communication", "Avoid unnecessary HTTP and serialization overhead.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["Direct guest linear-memory cmd_buf write in py_vm.rs"], "Replace stdout string return with binary ring buffer / Arrow struct."),
    mk("PAR-06", S5, "Work-stealing scheduler", "Distribute work efficiently across CPU cores.", "P1", "P1", "Partially Implemented", ["benchmarks/forge-1m/src_shared/forge_runner.rs"], ["Rayon / atomic work-stealing in Forge-1M & RL-Bench"], "Build Store-affine work-stealing queue for variable-length Python turns."),
    mk("PAR-07", S5, "Asynchronous execution", "Avoid blocking workers while environments wait.", "P0", "P0-Scale", "Implemented", ["vendor/wasmer-engine/lib/engine/src/entities/store/async_.rs"], ["Async call_async support in wasmer-engine"], "Integrate async suspension with GPU inference batching."),
    mk("PAR-08", S5, "Priority scheduling", "Prioritize urgent or latency-sensitive workloads.", "P1", "P1", "Not Implemented", [], [], "Add multi-queue priority admission in worker pool."),
    mk("PAR-09", S5, "Backpressure", "Prevent overloaded workers from accepting unlimited work.", "P1", "P1", "Not Implemented", [], [], "Enforce RSS watermark & queue depth backpressure."),
    mk("PAR-10", S5, "NUMA-aware scheduling", "Optimize execution on large production servers.", "P1", "P1", "Not Implemented", [], [], "Pin worker Stores and CoW base memfds per Linux NUMA socket."),
    mk("PAR-11", S5, "Distributed worker pools", "Execute environments across multiple machines.", "P1", "P1", "Not Implemented", [], [], "Build gRPC distributed rollout coordinator."),
    mk("PAR-12", S5, "Autoscaling", "Adjust capacity according to workload demand.", "P1", "P1", "Not Implemented", [], [], "Add K8s HPA / queue-lag autoscaler metrics."),
    mk("PAR-13", S5, "Elastic cloud bursting", "Move excess workloads to additional infrastructure.", "P2", "P2", "Not Implemented", [], [], "Overflow local BYOC workers to Managed Cloud."),
    mk("PAR-14", S5, "Environment migration", "Move supported environment state between workers.", "P1", "P1", "Not Implemented", [], [], "Build on CHK-14..16 delta checkpoint transfer."),
    mk("PAR-15", S5, "Failure recovery", "Recover workloads after worker or machine failures.", "P1", "P1", "Not Implemented", [], [], "Retry lost rollout shards from last persisted checkpoint."),

    # --- SECTION 6: RL-01..28 ---
    mk("RL-01", S6, "Environment lifecycle", "Create, reset, step and close environments.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["OmniWorld boot / step / rewind-reset / drop lifecycle"], "Standardize Rust & Python trait."),
    mk("RL-02", S6, "Observation interface", "Return environment observations to models.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/omniworld_core.py"], ["16-dim float vector + text/SQL outputs"], "Support structured dict, tensor, and token/text observations."),
    mk("RL-03", S6, "Action interface", "Execute model-generated actions.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/omniworld_core.py"], ["Discrete actions & arbitrary Python code execution"], "Add multi-tool JSON/code action parser for ChronoLab LLM mode."),
    mk("RL-04", S6, "Stateful multi-turn execution", "Maintain environment state throughout long episodes.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/omniworld_core.py"], ["40-to-1,000 turn stateful SQLite+Python episodes"], "Extend to pandas + online scikit-learn state in ChronoLab."),
    mk("RL-05", S6, "Parallel rollouts", "Run multiple attempts at the same task.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["16-core parallel rollouts & 256-way crisis fan-out"], "Package for grouped GRPO prompt batches."),
    mk("RL-06", S6, "Reward execution", "Calculate rewards using deterministic grading code.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench3_stability_and_cheating.py"], ["0.0% reward variance under 95%+ CPU load"], "Package reusable SQL/pytest/math verifier library."),
    mk("RL-07", S6, "Private verifiers", "Isolate grading rules from the agent.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench3_stability_and_cheating.py"], ["Split-sandbox verifier blocked 25/25 reward-hacking attacks"], "Add read-only CoW snapshot mount between agent and verifier sandboxes."),
    mk("RL-08", S6, "Trajectory collection", "Record actions, observations, rewards and outcomes.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/rl.rs"], ["TrajStep + GAE trajectory buffers"], "Export trajectories in Parquet / HuggingFace Dataset format (RL-19)."),
    mk("RL-09", S6, "Infrastructure fault handling", "Distinguish runtime failures from incorrect AI answers.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench4_locked_servers_and_crashes.py"], ["150/150 fatal C traps isolated and tagged cleanly"], "Standardize FaultKind enum in SDK responses."),
    mk("RL-10", S6, "Grouped rollout execution", "Support GRPO-style groups of attempts.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["8-way counterfactual group rollouts per state"], "Wire directly into Qwen2.5 LoRA GRPO loop."),
    mk("RL-11", S6, "PPO integration", "Support policy-gradient training frameworks.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/rl.rs"], ["5-seed clipped PPO + GAE bit-matched against Native Python (18.791 vs 18.791)"], "Add PyTorch Recurrent PPO & CleanRL/TRL wrappers."),
    mk("RL-12", S6, "GRPO integration", "Support language-model post-training.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/rl.rs"], ["Tree-GRPO advantage math validated on neural policy"], "Run actual Qwen2.5-0.5B CPU LoRA GRPO post-training on ChronoLab."),
    mk("RL-13", S6, "Tree-GRPO support", "Enable branching-based training algorithms.", "P1", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/main.rs"], ["3.18x faster than os.fork(); 2.43x-4.26x OOD reward lift"], "Validate Tree-GRPO on real multi-turn LLM LoRA post-training."),
    mk("RL-14", S6, "MCTS support", "Explore alternative decisions through tree search.", "P1", "P1", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["Stage 3B Depth 8 beam-MCTS caught Turn-7 bankruptcy trap (+1.63 lift)"], "Add PUCT value/prior MCTS helper in Python SDK."),
    mk("RL-15", S6, "Long-horizon episodes", "Support thousands of sequential actions.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["1,000 live turns with the guest horizon checked at each step (INF-09a)"], "Stress-test 5,000-turn episodes for zero heap drift."),
    mk("RL-16", S6, "Multi-agent environments", "Support cooperating and competing agents.", "P1", "P1", "Partially Implemented", ["benchmarks/omniworld/omniworld_core.py"], ["4-entity market economy inside single sandbox"], "Connect separate agent sandboxes over wlk-vnet-switch."),
    mk("RL-17", S6, "Branch pruning", "Limit computational growth when exploring alternatives.", "P1", "P1", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["Beam-width=8 pruning & bankrupt-branch pruning (160/256 pruned)"], "Add configurable memory-budget & value-threshold pruners."),
    mk("RL-18", S6, "Reward parity testing", "Verify equivalent rewards across execution backends.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/results/"], ["Cell A (Native Python) == Cell B (Wasmer 8) to 3 decimal places (18.791)"], "Package into automated customer parity CLI (INF-17)."),
    mk("RL-19", S6, "Replay datasets", "Export recorded trajectories for debugging and training.", "P1", "P1", "Not Implemented", [], [], "Export Arrow/Parquet trajectory & branch-tree archives."),
    mk("RL-20", S6, "Environment registry", "Distribute reusable RL environments and verifiers.", "P1", "P1", "Not Implemented", ["vendor/wasmer-next/lib/package/"], [], "Publish versioned .webc RL environment templates."),
    mk("RL-21", S6, "Dead-group hindsight rewind rescue", "Rewind all-zero failed GRPO groups 1-2 turns to salvage gradients.", "P1", "P1", "Not Implemented", [], [], "Implement rolling turn-snapshot ring buffer + automatic dead-group rewind."),
    mk("RL-22", S6, "Step-level counterfactual credit (Vine-GRPO)", "Turn-local group advantages via live branching without separate PRM.", "P1", "P1", "Partially Implemented", ["benchmarks/omniworld/engine/src/rl.rs"], ["CounterfactualNode distillation verified"], "Extend to token-sequence multi-turn LLM GRPO updates."),
    mk("RL-23", S6, "Sandboxed host tool & sub-LLM RPC", "Yield from Wasm to call host tools/LLMs with replay logging.", "P0", "P0-Launch", "Not Implemented", [], [], "Implement Monty-compatible external_lookup host callback protocol."),
    mk("RL-24", S6, "Async off-policy rollout buffer", "Decouple CPU environment stepping from GPU token generation waves.", "P0", "P0-Scale", "Not Implemented", [], [], "Build policy-versioned async rollout queue for vLLM + veRL."),
    mk("RL-25", S6, "Anti-reward-hacking canary & monkey-patch traps", "Detect sys._getframe, builtins tampering, and test snooping.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/rl-bench/bench3_stability_and_cheating.py"], ["25/25 reward-hacking attacks blocked"], "Expand to 40-exploit LLM red-team suite in ChronoLab."),
    mk("RL-26", S6, "Hard-state snapshot mining (Failure Bank)", "Archive high-uncertainty mid-episode snapshots as future start states.", "P1", "P1", "Not Implemented", [], [], "Implement prioritized snapshot replay sampler."),
    mk("RL-27", S6, "Multi-modal binary observation framing", "Zero-copy PNG/canvas/audio/chart observation buffers.", "P2", "P2", "Not Implemented", [], [], "Add binary frame channel for visual/audio gyms."),
    mk("RL-28", S6, "Turnkey public leaderboard adapters", "Adapters for LiveCodeBench, MATH-500, BFCL, Tau-bench, Vending-Bench.", "P0", "P0-Launch", "Not Implemented", [], [], "Package 5 standard public benchmarks on Wasmer 8."),

    # --- SECTION 7: AGT-01..25 ---
    mk("AGT-01", S7, "Persistent agent environments", "Run agents continuously for hours, days or weeks.", "P0", "P0-Scale", "Not Implemented", [], [], "Validate 24-72h Agent Marathon soak."),
    mk("AGT-02", S7, "Durable execution", "Resume agents after interruptions.", "P0", "P0-Scale", "Not Implemented", [], [], "Build on CHK-13 persistent checkpoints + AGT-22 cassette proxy."),
    mk("AGT-03", S7, "Suspend and resume", "Pause inactive agents without losing their state.", "P0", "P0-Scale", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["In-RAM CoW snapshot/restore working"], "Add disk/NVMe page-out suspend (AGT-21)."),
    mk("AGT-04", S7, "Automatic checkpointing", "Save agent progress periodically.", "P0", "P0-Scale", "Not Implemented", [], [], "Auto-checkpoint at every N tool turns or external side-effect boundary."),
    mk("AGT-05", S7, "Agent recovery", "Restore the last valid checkpoint after failure.", "P0", "P0-Scale", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["In-memory rewind after crash/bankruptcy working"], "Automate supervisor crash-restart from disk checkpoint."),
    mk("AGT-06", S7, "Persistent workspaces", "Preserve code, files and databases.", "P0", "P0-Scale", "Partially Implemented", ["vendor/wasmer-next/wlk/crates/vfs-overlay/"], [], "Persist OverlayFs upper layers across restarts."),
    mk("AGT-07", S7, "Tool execution", "Execute Python, shell-compatible operations, SQL and APIs.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/"], ["Python + SQLite + HTTP validated"], "Add pure-WASIX POSIX shell + CLI bundle (LNG-23)."),
    mk("AGT-08", S7, "External tool connectivity", "Connect agents to approved external services.", "P1", "P1", "Not Implemented", ["vendor/wasmer-next/wlk/crates/policy/"], [], "Wire allow-listed egress + host RPC gateway."),
    mk("AGT-09", S7, "MCP integration", "Provide standardized access to external tools.", "P1", "P1", "Not Implemented", [], [], "Expose MCP client/server transport over WASIX stdio/SSE."),
    mk("AGT-10", S7, "Agent branching", "Explore alternative approaches without losing progress.", "P1", "P1", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["Live Python+SQLite+VFS branching validated"], "Expose high-level agent speculative branch API."),
    mk("AGT-11", S7, "Multi-agent orchestration", "Coordinate multiple autonomous agents.", "P1", "P1", "Not Implemented", [], [], "Build supervisor DAG/swarm router over WorldPool."),
    mk("AGT-12", S7, "Agent messaging", "Allow agents to communicate and exchange results.", "P1", "P1", "Partially Implemented", ["vendor/wasmer-next/wlk/crates/vnet-switch/"], [], "Add low-latency in-memory pub/sub mailbox channel."),
    mk("AGT-13", S7, "Event-driven execution", "Wake agents when external events occur.", "P1", "P1", "Not Implemented", [], [], "Trigger <10 ms CoW wake from webhook/queue ingress."),
    mk("AGT-14", S7, "Scheduled execution", "Run agents periodically or at specific times.", "P1", "P1", "Not Implemented", [], [], "Add cron trigger waking hibernated checkpoints."),
    mk("AGT-15", S7, "Human approval gates", "Pause before sensitive or irreversible actions.", "P1", "P1", "Not Implemented", [], [], "Checkpoint & suspend on policy-flagged external actions until approved."),
    mk("AGT-16", S7, "Idempotent tool execution", "Prevent duplicate external actions during retries.", "P0", "P0-Scale", "Not Implemented", [], [], "Deduplicate outbound tool calls by (agent_id, turn, call_hash)."),
    mk("AGT-17", S7, "Side-effect tracking", "Record external actions that cannot be rewound.", "P0", "P0-Scale", "Not Implemented", [], [], "Append irreversible external calls to tamper-evident side-effect ledger."),
    mk("AGT-18", S7, "Transaction compensation", "Support corrective actions when workflows fail.", "P1", "P1", "Not Implemented", [], [], "Register saga compensation handlers for committed external calls."),
    mk("AGT-19", S7, "Agent resource budgets", "Limit CPU, memory, time and tool consumption.", "P0", "P0-Launch", "Partially Implemented", ["vendor/wasmer-engine/lib/engine/src/entities/store/mod.rs"], ["64 MiB cap + Store::interrupter()"], "Add per-agent cumulative CPU-fuel & tool-call quotas."),
    mk("AGT-20", S7, "Persistent execution history", "Inspect and debug long-running agent activity.", "P1", "P1", "Not Implemented", [], [], "Build timeline viewer over saved checkpoints & tool logs."),
    mk("AGT-21", S7, "Scale-to-zero hibernation (0 MB idle RAM)", "Page inactive agents to NVMe/S3 and wake in <10 ms.", "P0", "P0-Scale", "Not Implemented", [], [], "Implement file-backed demand-paged checkpoint wake."),
    mk("AGT-22", S7, "Outbound HTTP cassette proxy & idempotency gateway", "Record external HTTP calls and short-circuit duplicates on recovery.", "P0", "P0-Scale", "Not Implemented", [], [], "Build host HTTP/TLS intercepting cassette proxy."),
    mk("AGT-23", S7, "Speculative dry-run world fork", "Test risky code/SQL edits on a CoW clone before live commit.", "P1", "P1", "Not Implemented", [], [], "Add world.fork(dry_run=True) with outbound network blocked."),
    mk("AGT-24", S7, "Live code & schema hot-migration", "Upgrade agent code without wiping persisted workspace state.", "P1", "P1", "Not Implemented", [], [], "Decouple code base image upgrades from persistent data overlay."),
    mk("AGT-25", S7, "Zero-secret host credential broker", "Inject OAuth/API headers outside guest Wasm memory.", "P0", "P0-Launch", "Not Implemented", [], [], "Strip secrets from guest env; inject at host egress proxy."),

    # --- SECTION 8: RT-01..15 ---
    mk("RT-01", S8, "Low-latency execution", "Minimize execution overhead.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/", "benchmarks/forge-1m/"], ["records/INF-09a/02-experiment-and-benchmark.json"], "Eliminate remaining stdout string parsing via binary buffers."),
    mk("RT-02", S8, "Predictable tail latency", "Reduce unexpected latency spikes.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/results/wasmer8_omniworld_results.json"], ["Rewind p50=31.6 us, p95=65.1 us, p99=101.3 us"], "Measure p99.9 and p99.99 under 24h sustained load."),
    mk("RT-03", S8, "Preallocated memory", "Avoid expensive allocations during critical execution.", "P1", "P1", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["Preallocated cmd_buf_ptr & warm executor pool"], "Add preallocated CowMemBuffer slab pool."),
    mk("RT-04", S8, "CPU affinity", "Pin workloads to dedicated CPU cores.", "P1", "P1", "Not Implemented", [], [], "Add Linux pthread_setaffinity_np / macOS QoS pinning."),
    mk("RT-05", S8, "Priority execution queues", "Prioritize latency-sensitive operations.", "P1", "P1", "Not Implemented", [], [], "Add real-time vs batch lane scheduler."),
    mk("RT-06", S8, "Deadline-aware scheduling", "Detect and handle missed execution deadlines.", "P1", "P1", "Not Implemented", [], [], "Attach per-call deadline budget to Store::interrupter()."),
    mk("RT-07", S8, "Low-overhead event processing", "Process continuous streams of events.", "P1", "P1", "Not Implemented", [], [], "Benchmark 1M+ msg/s ring-buffer event ingestion."),
    mk("RT-08", S8, "Shared-memory ring buffers", "Transfer data between components efficiently.", "P1", "P1", "Not Implemented", [], [], "Implement lock-free SPSC/MPMC host-guest ring buffers."),
    mk("RT-09", S8, "Binary messaging", "Reduce serialization and parsing costs.", "P1", "P1", "Not Implemented", [], [], "Replace text protocols with zero-copy flat/rkyv frames."),
    mk("RT-10", S8, "High-precision timestamps", "Accurately measure and order events.", "P1", "P1", "Implemented", [], ["ns-resolution monotonic timers used across benchmarks"], "Expose cycle-counter / monotonic ns telemetry headers."),
    mk("RT-11", S8, "Streaming interfaces", "Support continuous audio, financial and application data.", "P1", "P1", "Not Implemented", [], [], "Add bidirectional streaming host-guest channel."),
    mk("RT-12", S8, "Real-time resource reservation", "Reserve resources for latency-critical workloads.", "P2", "P2", "Not Implemented", [], [], "Dedicated pinned-core reservation pools."),
    mk("RT-13", S8, "Lock-free data structures", "Reduce synchronization overhead where appropriate.", "P2", "P2", "Not Implemented", [], [], "Remove GuestCtx Mutexes on single-threaded turn hot path."),
    mk("RT-14", S8, "Kernel-bypass networking", "Explore specialized ultra-low-latency networking.", "P2", "P2", "Not Implemented", [], [], "Evaluate io_uring / AF_XDP host ingress."),
    mk("RT-15", S8, "Latency observability", "Measure p50, p95, p99, p99.9 and p99.99 latency.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/main.rs"], ["p50/p95/p99 recorded today"], "Add HDRHistogram p99.9 & p99.99 to all benchmark runners."),

    # --- SECTION 9: FIN-01..15 ---
    mk("FIN-01", S9, "Historical market replay", "Reproduce historical trading sessions.", "P1", "P1", "Partially Implemented", ["benchmarks/rl-bench/bench2_real_python_cliff.py"], ["1.9M-row financial trade ledger processed in 631 ms"], "Build tick-level limit-order-book replay gym."),
    mk("FIN-02", S9, "Parallel strategy backtesting", "Test thousands of trading strategies simultaneously.", "P1", "P1", "Not Implemented", [], [], "Run 1,000 isolated Python/Rust strategies over shared read-only tick mmap."),
    mk("FIN-03", S9, "Market-state snapshots", "Save and restore simulated market conditions.", "P1", "P1", "Validated", ["benchmarks/omniworld/omniworld_core.py"], ["Market regime, rival prices, debt & ledger snapshotted"], "Extend to full limit-order-book depth snapshots."),
    mk("FIN-04", S9, "Counterfactual simulations", "Explore alternative market scenarios.", "P1", "P1", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["256-way counterfactual shock fan-out in 50.4 ms"], "Benchmark shock counterfactuals on real market tick data."),
    mk("FIN-05", S9, "Strategy isolation", "Execute customer-defined trading strategies securely.", "P1", "P1", "Validated", ["benchmarks/rl-bench/bench3_stability_and_cheating.py"], ["Full Wasm memory/network isolation"], "Add deterministic fuel budget per tick callback."),
    mk("FIN-06", S9, "Risk calculation engine", "Run isolated financial risk models.", "P1", "P1", "Partially Implemented", ["benchmarks/omniworld/omniworld_core.py"], ["Covenant/VaR balance-sheet checks"], "Add vectorized Monte-Carlo VaR benchmark."),
    mk("FIN-07", S9, "Order-book simulation", "Reproduce market liquidity and order matching.", "P1", "P1", "Not Implemented", [], [], "Implement deterministic price-time priority matching guest."),
    mk("FIN-08", S9, "Event ordering", "Preserve the sequence of market events.", "P1", "P1", "Implemented", ["benchmarks/omniworld/omniworld_core.py"], ["Strict monotonic sequence ledger"], "Verify multi-venue timestamp tie-breaking."),
    mk("FIN-09", S9, "Fixed-point arithmetic", "Support precise monetary calculations.", "P1", "P1", "Partially Implemented", ["benchmarks/omniworld/omniworld_core.py"], ["GAAP debit==credit assertion"], "Switch monetary ledgers to exact i64 micro-cents / Decimal."),
    mk("FIN-10", S9, "Market data adapters", "Connect to supported financial data feeds.", "P2", "P2", "Not Implemented", [], [], "Parquet/Arrow/ITCH historical feed readers."),
    mk("FIN-11", S9, "Trading execution adapters", "Connect strategies to approved execution systems.", "P2", "P2", "Not Implemented", [], [], "FIX / REST simulated & gated execution sink."),
    mk("FIN-12", S9, "Pre-trade risk controls", "Validate orders before submission.", "P2", "P2", "Not Implemented", [], [], "Host-enforced max position & drawdown circuit breaker."),
    mk("FIN-13", S9, "Emergency kill switches", "Immediately stop faulty trading strategies.", "P2", "P2", "Implemented", ["vendor/wasmer-engine/lib/engine/src/entities/store/mod.rs"], ["Store::interrupter() immediate trap"], "Benchmark <10 us kill-switch latency across 1,000 sandboxes."),
    mk("FIN-14", S9, "Financial audit trails", "Record decisions, events and transactions.", "P1", "P1", "Validated", ["benchmarks/omniworld/omniworld_core.py"], ["CoW audit.jsonl + SQLite double-entry ledger"], "Add cryptographic hash-chained audit export."),
    mk("FIN-15", S9, "Ultra-low-latency execution", "Evaluate Wasmer for live HFT critical paths.", "P2", "P2", "Not Implemented", [], [], "Benchmark Wasm vs native C++ tick-to-trade nanoseconds."),

    # --- SECTION 10: SEC-01..23 ---
    mk("SEC-01", S10, "Memory isolation", "Prevent workloads from accessing each other's memory.", "P0", "P0-Launch", "Validated", ["vendor/wasmer-engine/lib/vm/src/memory.rs"], ["bench4: 150 OOB/crash injections, 0 neighbor canary bytes touched"], "Maintain across shared-buffer views."),
    mk("SEC-02", S10, "Filesystem isolation", "Prevent unauthorized file access.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench3_stability_and_cheating.py"], ["Blocked /etc, parent dir traversal, and host FS reads"], "Audit symlink escape edge cases in wlk-vfs."),
    mk("SEC-03", S10, "Network isolation", "Restrict unauthorized network connections.", "P0", "P0-Launch", "Validated", ["vendor/wasmer-next/wlk/crates/policy/", "benchmarks/rl-bench/bench3_stability_and_cheating.py"], ["0 unauthorized socket escapes"], "Test L7 DNS/HTTP policy rules (SEC-20)."),
    mk("SEC-04", S10, "CPU execution limits", "Stop runaway computations.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench3_stability_and_cheating.py"], ["Blocked while True: pass bombs where Monty default hung"], "Combine Cranelift fuel metering (ENG-17) + Store::interrupter()."),
    mk("SEC-05", S10, "Memory limits", "Prevent workloads from exhausting host memory.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["Hard 64 MiB PY_MAX_PAGES cap in LinearMemory::grow"], "Test 10GB allocation bomb inside NumPy/pandas."),
    mk("SEC-06", S10, "Execution interruption", "Terminate infinite loops and stalled workloads.", "P0", "P0-Launch", "Implemented", ["vendor/wasmer-engine/lib/engine/src/entities/store/mod.rs"], ["Store::interrupter() + poll page in wasmer-engine"], "Enable CompilerConfig::enable_host_interrupts in ChronoLab fault storm."),
    mk("SEC-07", S10, "Crash containment", "Prevent individual workload failures from crashing workers.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench4_locked_servers_and_crashes.py"], ["850/850 valid tasks completed alongside 150 fatal C traps in 27.1 ms"], "Test Cython/C-extension segfault containment under dlopen."),
    mk("SEC-08", S10, "Capability-based permissions", "Explicitly control what each environment can access.", "P0", "P0-Launch", "Implemented", ["vendor/wasmer-next/wlk/crates/policy/"], ["wlk-policy capability crate"], "Expose declarative capability manifest in Python SDK."),
    mk("SEC-09", S10, "Secrets management", "Protect credentials and sensitive information.", "P1", "P1", "Not Implemented", [], [], "Implement via Zero-Secret Host Credential Broker (AGT-25)."),
    mk("SEC-10", S10, "Private verifier isolation", "Prevent agents from accessing grading information.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench3_stability_and_cheating.py"], ["25/25 reward-tampering exploits blocked"], "Formalize Split-Memory Verifier Vault API."),
    mk("SEC-11", S10, "Cross-branch isolation", "Prevent branches from corrupting one another.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["32,768 diverged branches + COMMIT vs ROLLBACK zero cross-talk (vs os.fork file corruption!)"], "Verify across dlopen side-module globals & WAL files."),
    mk("SEC-12", S10, "Unprivileged execution", "Operate without root, privileged Docker or KVM.", "P0", "P0-Launch", "Validated", ["benchmarks/rl-bench/bench4_locked_servers_and_crashes.py"], ["4,096 sandboxes ran in 326.7 ms inside OS non-root network-denied sandbox-exec where Docker & Firecracker failed"], "Validate inside Linux Apptainer/Slurm and K8s restricted pods."),
    mk("SEC-13", S10, "Tenant isolation", "Securely separate different customers.", "P1", "P1", "Not Implemented", [], [], "Enforce separate OS worker processes per tenant (SEC-19)."),
    mk("SEC-14", S10, "Snapshot encryption", "Protect persisted environment state.", "P1", "P1", "Not Implemented", [], [], "AES-256-GCM / ChaCha20-Poly1305 per-tenant snapshot encryption."),
    mk("SEC-15", S10, "Artifact signing", "Verify trusted runtime packages and snapshots.", "P1", "P1", "Not Implemented", [], [], "Ed25519 signature check on .wasmu and base snapshots."),
    mk("SEC-16", S10, "Security auditing", "Independently assess runtime isolation and vulnerabilities.", "P0", "P0-Scale", "Partially Implemented", ["benchmarks/rl-bench/bench3_stability_and_cheating.py"], ["25-attack internal exploit suite"], "Expand automated fuzzing & external audit checklist."),
    mk("SEC-17", S10, "Egress controls", "Restrict external data transmission.", "P1", "P1", "Partially Implemented", ["vendor/wasmer-next/wlk/crates/policy/"], [], "Add domain/CIDR/rate egress rules in wlk-policy."),
    mk("SEC-18", S10, "Resource exhaustion protection", "Limit files, sockets, threads and other resources.", "P0", "P0-Launch", "Partially Implemented", ["vendor/wasmer-next/wlk/crates/kernel/"], [], "Enforce max open FDs, VFS overlay bytes, and thread count caps."),
    mk("SEC-19", S10, "Process-per-tenant + hardware MPK isolation", "Defend multi-tenant workers against Spectre/side-channel reads.", "P1", "P1", "Not Implemented", [], [], "Isolate tenants across separate seccomp-jailed OS worker pools."),
    mk("SEC-20", S10, "Prompt-injection DLP & DNS/egress firewall", "Block covert DNS/HTTP exfiltration of private workspace data.", "P1", "P1", "Not Implemented", [], [], "Inspect outbound URLs/DNS queries against workspace secret fingerprints."),
    mk("SEC-21", S10, "Verifiable rollout receipts", "Signed cryptographic proofs of (module, seed, actions, fuel, reward).", "P2", "P2", "Not Implemented", [], [], "Emit Ed25519 signed execution receipts for decentralized RL & audits."),
    mk("SEC-22", S10, "Linux host outer jail (seccomp-bpf + Landlock)", "Wrap Wasmer host runner in an unprivileged Linux syscall jail.", "P0", "P0-Scale", "Not Implemented", [], [], "Add Linux Landlock + seccomp filter startup profile."),
    mk("SEC-23", S10, "SOC 2 / HIPAA / Zero-Data-Retention mode", "Ephemeral zeroed memory & compliance logging.", "P1", "P1", "Not Implemented", [], [], "Zero CoW pages before deallocation in compliance mode."),

    # --- SECTION 11: SDK-01..18 ---
    mk("SDK-01", S11, "Python SDK", "pip install wasmer-rl or unified Wasmer SDK.", "P0", "P0-Launch", "Not Implemented", ["vendor/wasmer-next/lib/sdk/"], [], "Build PyO3 shared-memory wasmer-rl Python package."),
    mk("SDK-02", S11, "Rust SDK", "Native runtime integration.", "P0", "P0-Launch", "Partially Implemented", ["vendor/wasmer-engine/lib/engine/", "benchmarks/omniworld/engine/"], ["Internal Rust engine crate working"], "Extract clean public wasmer-world Rust crate."),
    mk("SDK-03", S11, "JavaScript SDK", "Agent and application integrations.", "P1", "P1", "Partially Implemented", ["vendor/wasmer-next/lib/napi/", "vendor/wasmer-next/lib/sdk/js/"], ["napi and JS bindings crates present"], "Expose snapshot/fork/rewind APIs to Node/TS."),
    mk("SDK-04", S11, "Environment creation", "world.create()", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["boot_golden_master"], "Expose ergonomic Builder API in Rust & Python."),
    mk("SDK-05", S11, "Execution", "world.exec()", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["exec_python"], "Support code, CLI command, and typed function calls."),
    mk("SDK-06", S11, "Environment stepping", "world.step()", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/main.rs"], ["env_step"], "Standardize Gymnasium-compatible step signature."),
    mk("SDK-07", S11, "Batch execution", "pool.step_batch()", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/main.rs"], ["16-thread parallel fleet step"], "Expose GIL-free parallel batch call in PyO3."),
    mk("SDK-08", S11, "Snapshot creation", "world.snapshot()", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["85.7 us CoW snapshot"], "Wrap in opaque SnapshotHandle in Python/Rust SDKs."),
    mk("SDK-09", S11, "Branching", "world.fork()", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["231,556 worlds/sec CoW fork"], "Expose world.fork(n=K, reseed=...) in SDK."),
    mk("SDK-10", S11, "Rewinding", "world.rewind()", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["31.6 us median rewind"], "Expose world.rewind(snap_id) in SDK."),
    mk("SDK-11", S11, "Reset", "world.reset()", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["env_boot via 31.6 us rewind to base_snap"], "Expose world.reset(seed=...) in SDK."),
    mk("SDK-12", S11, "Persistence", "world.save() / world.restore()", "P1", "P1", "Not Implemented", [], [], "Build on CHK-13..15 compressed disk snapshots."),
    mk("SDK-13", S11, "Suspend and resume", "world.suspend() / world.resume()", "P1", "P1", "Not Implemented", [], [], "Build on AGT-21 demand-paged hibernation."),
    mk("SDK-14", S11, "Event subscription", "world.subscribe()", "P1", "P1", "Not Implemented", [], [], "Stream stdout, metrics, and trace events asynchronously."),
    mk("SDK-15", S11, "Resource configuration", "CPU, RAM, permissions and execution limits.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["DynamicCowTunables 64 MiB + stack limits"], "Unify fuel, wall-timeout, RAM, VFS, and network limits in WorldConfig."),
    mk("SDK-16", S11, "REST/gRPC APIs", "Remote execution and environment management.", "P1", "P1", "Not Implemented", [], [], "Ship wasmer-rl-server with gRPC + REST endpoints."),
    mk("SDK-17", S11, "CLI", "Create, execute, inspect and benchmark environments.", "P0", "P0-Launch", "Partially Implemented", ["vendor/wasmer-next/lib/cli/"], ["wasmer CLI builds and runs WASIX packages"], "Add wasmer world {bench, snapshot, verify-parity} subcommands."),
    mk("SDK-18", S11, "Debugging tools", "Inspect snapshots, trajectories and execution failures.", "P1", "P1", "Not Implemented", [], [], "Pair with CHK-25 world.diff() inspector."),

    # --- SECTION 12: INT-01..18 ---
    mk("INT-01", S12, "SandboxFusion", "RLVR and code verification.", "P0", "P0-Launch", "Not Implemented", [], [], "Build drop-in POST /run_code SandboxFusion-compatible server."),
    mk("INT-02", S12, "Pydantic Monty", "Python code-mode agents.", "P0", "P0-Launch", "Not Implemented", [], [], "Build Monty external_lookup drop-in replacement shim."),
    mk("INT-03", S12, "veRL", "Large-scale RL post-training.", "P0", "P0-Launch", "Not Implemented", [], [], "Build veRL reward manager & branchable tool-env backend."),
    mk("INT-04", S12, "Hugging Face TRL", "PPO and GRPO training.", "P0", "P0-Launch", "Not Implemented", [], [], "Build TRL GRPOTrainer Wasmer reward & multi-turn environment integration."),
    mk("INT-05", S12, "OpenEnv", "Stateful RL environments.", "P0", "P0-Launch", "Not Implemented", [], [], "Build WasmerOpenEnvProvider replacing Docker/UVProvider."),
    mk("INT-06", S12, "Prime Verifiers", "Reward verification and RL environments.", "P0", "P0-Launch", "Not Implemented", [], [], "Build WasmerPythonEnv & WasmerStatefulToolEnv for verifiers."),
    mk("INT-07", S12, "Gymnasium", "Standard RL environment interfaces.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/omniworld/omniworld_core.py"], ["step/obs/reward/done/info tuple matches Gym"], "Implement full gymnasium.Env & gymnasium.vector.VectorEnv subclasses."),
    mk("INT-08", S12, "SkyRL", "Distributed RL training.", "P1", "P1", "Not Implemented", [], [], "Test SkyRL trajectory runner against SandboxFusion/OpenEnv shim."),
    mk("INT-09", S12, "OpenRLHF", "RLHF infrastructure.", "P1", "P1", "Not Implemented", [], [], "Add remote reward server adapter for OpenRLHF."),
    mk("INT-10", S12, "NVIDIA NeMo Gym", "RL environment infrastructure.", "P1", "P1", "Not Implemented", [], [], "Provide NeMo Gym sandbox execution adapter."),
    mk("INT-11", S12, "Tinker", "Model post-training ecosystem.", "P1", "P1", "Not Implemented", [], [], "Provide low-latency local/cluster verifier hook for Tinker."),
    mk("INT-12", S12, "FastMCP", "Agent code execution.", "P1", "P0-Launch", "Not Implemented", [], [], "Plug Monty external_lookup shim into FastMCP CodeMode."),
    mk("INT-13", S12, "Pydantic AI", "Production AI agents.", "P1", "P1", "Not Implemented", [], [], "Provide Pydantic AI safe Python toolset backed by Wasmer 8."),
    mk("INT-14", S12, "LangGraph", "Long-horizon agent workflows.", "P1", "P1", "Not Implemented", [], [], "Map LangGraph checkpointer to Wasmer CoW world snapshots."),
    mk("INT-15", S12, "Dify", "Agent and workflow execution.", "P1", "P1", "Not Implemented", [], [], "Drop-in replacement for dify-sandbox HTTP code runner."),
    mk("INT-16", S12, "E2B-compatible API", "Existing sandbox customers.", "P2", "P2", "Not Implemented", [], [], "Compatibility gateway for E2B Python CodeInterpreter SDK."),
    mk("INT-17", S12, "Ray", "Distributed execution.", "P1", "P1", "Not Implemented", [], [], "Wrap WorldPool as a NUMA-pinned Ray Actor."),
    mk("INT-18", S12, "OpenTelemetry", "Enterprise observability.", "P1", "P1", "Not Implemented", [], [], "Emit OTel spans & Prometheus metrics from worker daemon."),

    # --- SECTION 13: INF-01..18 ---
    mk("INF-01", S13, "Kubernetes deployment", "Restricted, unprivileged execution.", "P0", "P0-Launch", "Partially Implemented", ["benchmarks/rl-bench/bench4_locked_servers_and_crashes.py"], ["Non-root lockdown verified on macOS"], "Ship Helm chart tested under K8s PodSecurity=restricted."),
    mk("INF-02", S13, "Slurm deployment", "Execution inside AI training clusters.", "P0", "P0-Launch", "Not Implemented", [], [], "Ship static Linux binary + Apptainer/srun launch script."),
    mk("INF-03", S13, "Enterprise BYOC", "Deploy Wasmer inside customer infrastructure.", "P0", "P0-Launch", "Not Implemented", [], [], "Package offline-capable binary + license key verification."),
    mk("INF-04", S13, "Air-gapped deployment", "Operate without public internet access.", "P1", "P1", "Partially Implemented", ["benchmarks/omniworld/engine/src/py_vm.rs"], ["Runs 100% from local pre-bundled rootfs & .wasmu"], "Bundle offline WASIX wheel mirror tarball."),
    mk("INF-05", S13, "Private Registry", "Distribute private applications and runtime images.", "P1", "P1", "Not Implemented", ["vendor/wasmer-next/lib/backend-api/"], [], "Support private registry auth & local OCI/webc mirror."),
    mk("INF-06", S13, "Worker supervisor", "Manage execution workers and recovery.", "P1", "P1", "Not Implemented", [], [], "Build crash-recovering multi-process supervisor daemon."),
    mk("INF-07", S13, "Managed Execution Cloud", "Fully hosted execution infrastructure.", "P1", "P1", "Not Implemented", [], [], "Multi-tenant Wasmer Edge RL/Episode cloud API."),
    mk("INF-08", S13, "Persistent storage", "Store snapshots, logs and artifacts.", "P1", "P1", "Not Implemented", [], [], "S3 / GCS / local NVMe checkpoint backend."),
    mk("INF-09", S13, "Monitoring", "CPU, memory, latency and failure metrics.", "P0", "P0-Scale", "Partially Implemented", ["benchmarks/omniworld/engine/src/main.rs"], ["phys_footprint, RSS, p50/p95/p99 logged"], "Export live /metrics Prometheus endpoint."),
    mk("INF-10", S13, "Distributed tracing", "Trace requests across environments and workers.", "P1", "P1", "Partially Implemented", ["vendor/wasmer-next/wlk/crates/trace/"], [], "Propagate traceparent across rollout requests."),
    mk("INF-11", S13, "Usage metering", "Measure execution, storage and resource consumption.", "P1", "P1", "Not Implemented", [], [], "Meter episode-hours, completed grades, and dirty-page RAM-seconds."),
    mk("INF-12", S13, "Billing", "Support usage-based and enterprise pricing.", "P1", "P1", "Not Implemented", [], [], "Emit signed usage rollups for BYOC & Managed Cloud billing."),
    mk("INF-13", S13, "Enterprise access controls", "RBAC, SSO and organizational permissions.", "P1", "P1", "Not Implemented", [], [], "Integrate org/token scopes with Wasmer backend."),
    mk("INF-14", S13, "Audit logging", "Record administrative and execution activity.", "P1", "P1", "Not Implemented", [], [], "Structured JSONL security & admin audit stream."),
    mk("INF-15", S13, "Rolling upgrades", "Upgrade workers without unnecessary workload loss.", "P1", "P1", "Not Implemented", [], [], "Drain active episodes or checkpoint-before-restart."),
    mk("INF-16", S13, "Disaster recovery", "Recover from infrastructure failures.", "P1", "P1", "Not Implemented", [], [], "Rehydrate durable agents from object-storage checkpoints."),
    mk("INF-17", S13, "Customer parity harness", "Validate complete workload migration.", "P0", "P0-Launch", "Not Implemented", [], [], "Build wasmer-rl verify-parity CLI comparing 1,000 customer runs offline."),
    mk("INF-18", S13, "OEM runtime licensing", "Distribute Wasmer through cloud providers.", "P2", "P2", "Not Implemented", [], [], "Embeddable OEM daemon for GPU clouds (Runpod, Prime, etc.)."),

    # --- SECTION 18: APP-01..07 (TRACK B) ---
    mk("APP-01", S18, "<50 ms InstaBoot wake-from-sleep previews", "Wake sleeping Python/Node/PHP AI-generated preview apps in <50 ms.", "P0", "P0-Scale", "Not Implemented", [], [], "Benchmark FastAPI/Reflex & PHP wake-from-checkpoint vs containers/Blaxel."),
    mk("APP-02", S18, "Browser-to-Edge seamless promotion", "Preview in browser Wasm and publish identical WASIX app to Edge in <1s.", "P1", "P1", "Partially Implemented", ["vendor/wasmer-next/wlk/crates/vfs-web/"], [], "Build end-to-end browser Wasm -> Edge deploy flow."),
    mk("APP-03", S18, "In-sandbox HMR & file-watcher dev loop", "Fast hot-reload inside OverlayFs as AI coding agents stream file edits.", "P0", "P0-Scale", "Not Implemented", [], [], "Add virtual inotify/file-watch notifications on OverlayFs writes."),
    mk("APP-04", S18, "Coupled App + Database undo/branching", "Rewind both code files and SQLite/embedded DB together on prompt undo.", "P0", "P0-Launch", "Validated", ["benchmarks/omniworld/engine/src/main.rs"], ["CoW VFS files + SQLite rewound together in 31.6 us"], "Expose as prompt-checkpoint API for AI app builders."),
    mk("APP-05", S18, "White-label multi-tenant preview routing & TLS", "Custom wildcard preview domains, iframe auth, and rate limits.", "P0", "P0-Scale", "Not Implemented", [], [], "Add multi-tenant Host-header sandbox router."),
    mk("APP-06", S18, "Turnkey WordPress / PHP / Laravel WASIX builder stack", "1-second PHP + SQLite/MySQL preview-to-live stack.", "P1", "P1", "Not Implemented", [], [], "Benchmark WASIX PHP + SQLite instant clone for WP AI builders."),
    mk("APP-07", S18, "Builder OEM billing & revenue-share API", "Per-generated-app usage metering for white-label AI app platforms.", "P1", "P1", "Not Implemented", [], [], "Emit per-app-id request & active-ms telemetry."),

    # --- SECTION 19: WEB-01..04 (TRACK C) ---
    mk("WEB-01", S19, "High-density Wasm HTML/DOM-to-Markdown & A11y parser", "Extract clean Markdown/JSON at 10k+ pages/s/node without booting Chrome.", "P1", "P1", "Not Implemented", [], [], "Compile Rust html5ever/readability Wasm extractor benchmark."),
    mk("WEB-02", S19, "Coupled Headless Browser + Wasmer Agent CoW Controller", "Snapshot cookies, localStorage, and Wasm agent state together.", "P1", "P1", "Not Implemented", [], [], "Build CDP session state + Wasm memory coordinated snapshotter."),
    mk("WEB-03", S19, "Per-sandbox residential proxy & cookie-jar isolation", "Route crawler sandboxes through isolated proxy tunnels.", "P1", "P1", "Not Implemented", ["vendor/wasmer-next/wlk/crates/vnet/"], [], "Add per-sandbox SOCKS5/HTTP CONNECT upstream policy in vnet."),
    mk("WEB-04", S19, "Deterministic Web Time-Machine HTTP/DOM cassettes", "Record live websites into branchable deterministic Wasm worlds for Web-Agent RL.", "P1", "P1", "Not Implemented", [], [], "Build HTTP/DOM cassette recorder & branchable Wasm replay server."),

    # --- SECTION 20: ACC-01..05 (GPU & ACCELERATORS) ---
    mk("ACC-01", S20, "High-throughput vLLM / SGLang continuous-batching bridge", "Multiplex 30k+ paused CPU worlds into GPU inference servers.", "P0", "P0-Scale", "Not Implemented", [], [], "Build async batched token/tool RPC client for vLLM/SGLang."),
    mk("ACC-02", S20, "Host-accelerated tensor/ONNX/embedding callouts", "Allow environments/verifiers to invoke host AMX/GPU embedding or judge models.", "P1", "P1", "Not Implemented", [], [], "Add gated host tensor/embedding inference import."),
    mk("ACC-03", S20, "Co-located GPU-node CPU governor (wasmer-rolloutd)", "Isolate spare CPU cores/RAM on 8xH100 nodes without starving NCCL/GPU drivers.", "P0", "P0-Scale", "Not Implemented", [], [], "Add cgroup/cpuset reserve guard leaving GPU driver cores untouched."),
    mk("ACC-04", S20, "ARM64 NEON / Apple AMX & x86 AVX-512 SIMD pass-through", "Maximize vector throughput for NumPy, DuckDB, and physics engines.", "P1", "P1", "Partially Implemented", ["vendor/wasmer-engine/lib/compiler-cranelift/"], ["ARM64 NEON 128-bit SIMD validated in Forge-1M"], "Benchmark x86_64 AVX2/AVX-512 codegen on Linux."),
    mk("ACC-05", S20, "RDMA / NVMe-oF fast remote checkpoint streaming", "Stream compressed checkpoints across multi-rack training clusters.", "P2", "P2", "Not Implemented", [], [], "Evaluate zero-copy network transfer for CHK-16."),
]

BENCHES = [
    {"id": "BENCH-01", "name": "Forge-1M", "proves": "1,000,000 live compiled 3D robotics sandboxes in <9.4 GiB RAM & deterministic SIMD RL", "competitors": "Wasmer 7, Singlepass, Native C, Docker", "status": "Validated", "path": "benchmarks/forge-1m/"},
    {"id": "BENCH-02", "name": "Python Time Machine", "proves": "4,096 resident CPython worlds, restored SQLite transactions and 1,000 active turns (INF-09a)", "competitors": "Native Python os.fork, pickle/deepcopy, Monty 1.7, Pyodide", "status": "Validated", "path": "benchmarks/omniworld/"},
    {"id": "BENCH-03", "name": "ChronoLab (OmniWorld V2)", "proves": "Unmodified WASIX Python + NumPy, pandas, and online scikit-learn branching across 12+ recursive levels", "competitors": "Native Python, Docker, Pyodide", "status": "Partially Implemented", "path": "benchmarks/omniworld/Wasmer-8-OmniWorld-v2-Frontier-Design.md"},
    {"id": "BENCH-04", "name": "RLVR Bench", "proves": "4,096 parallel tasks in 305 ms, 0.0% busy-server score flips, 25/25 reward hacks blocked", "competitors": "Pydantic Monty 1.7, Server Pyodide, Subprocesses, SandboxFusion", "status": "Validated", "path": "benchmarks/rl-bench/"},
    {"id": "BENCH-05", "name": "RL Training Bench", "proves": "5-seed controlled 2x2 PPO AND real Qwen2.5-0.5B CPU LoRA GRPO convergence & OOD generalization", "competitors": "Native Python Pool, Native os.fork, Stateless Replay", "status": "Partially Implemented", "path": "benchmarks/omniworld/"},
    {"id": "BENCH-06", "name": "Tree-RL Bench", "proves": "Multi-level recursive branching (Depth 8-16), dead-group rewind rescue, and learning efficiency", "competitors": "Native os.fork branching, Turn-0 replay execution", "status": "Partially Implemented", "path": "benchmarks/omniworld/"},
    {"id": "BENCH-07", "name": "Agent Marathon", "proves": "Persistent agents running 24-72 hours with scale-to-zero hibernation and crash recovery", "competitors": "Process-based agents, durable execution platforms", "status": "Not Implemented", "path": "benchmarks/"},
    {"id": "BENCH-08", "name": "Agent Swarm Bench", "proves": "1,024-16,384 cooperating agents communicating over in-memory wlk-vnet-switch", "competitors": "Native worker pools, Docker Compose networks", "status": "Not Implemented", "path": "benchmarks/"},
    {"id": "BENCH-09", "name": "Durable Execution Bench", "proves": "Checkpointing, HTTP cassette idempotency, and crash recovery without duplicate external effects", "competitors": "Temporal, Restate, DBOS", "status": "Not Implemented", "path": "benchmarks/"},
    {"id": "BENCH-10", "name": "Market Replay Bench", "proves": "1,000+ parallel isolated financial strategies & counterfactual market shock branches", "competitors": "Native Python, C++, Rust", "status": "Not Implemented", "path": "benchmarks/"},
    {"id": "BENCH-11", "name": "Real-Time Bench", "proves": "Predictable p50/p99/p99.99 tail latency under sustained 95%+ load", "competitors": "Native Rust/C++, Wasmtime", "status": "Not Implemented", "path": "benchmarks/"},
    {"id": "BENCH-12", "name": "Restricted Cluster Bench", "proves": "Zero-root execution inside non-root OS lockdowns, Slurm Apptainer, and K8s restricted pods", "competitors": "nsjail, Docker, Firecracker", "status": "Partially Implemented", "path": "benchmarks/rl-bench/bench4_locked_servers_and_crashes.py"},
    {"id": "BENCH-13", "name": "Security Bench", "proves": "Memory/FS/network isolation, OOM/loop containment, and 40-attack anti-reward-hacking resistance", "competitors": "Monty, Subprocesses, Docker, gVisor", "status": "Validated", "path": "benchmarks/rl-bench/bench3_stability_and_cheating.py"},
    {"id": "BENCH-14", "name": "Production Soak Bench", "proves": "Multi-hour 500k+ branch/rewind soak under 20% fault storm with ~0.00 MB RSS drift", "competitors": "Compatible competing runtimes", "status": "Not Implemented", "path": "benchmarks/"},
    {"id": "BENCH-15", "name": "O(T^2) Replay Cliff Bench", "proves": "O(1) (<50 us) mid-episode branching at Turn 4..64 after heavy pandas/sklearn setup vs O(T^2) replay", "competitors": "SandboxFusion, Docker, stateless cloud sandboxes", "status": "Not Implemented", "path": "benchmarks/"},
    {"id": "BENCH-16", "name": "8xH100 End-to-End Cluster TCO Bench", "proves": "Dollar cost per 1M episodes & GPU stall reduction on Qwen2.5-7B + vLLM + veRL GRPO", "competitors": "veRL + Docker/SandboxFusion, Modal, E2B, Prime Sandboxes", "status": "Not Implemented", "path": "benchmarks/"},
    {"id": "BENCH-17", "name": "InstaBoot App-Preview Wake Race (Track B)", "proves": "<50 ms full-stack Python/PHP wake-from-sleep + coupled App+DB prompt undo", "competitors": "Docker/Cloud Run, Fly.io, WebContainers, Blaxel", "status": "Not Implemented", "path": "benchmarks/"},
    {"id": "BENCH-18", "name": "Web Time-Machine Bench (Track C)", "proves": "Deterministic branchable multi-turn Web-Agent RL over recorded HTTP/DOM cassettes", "competitors": "Live headless browser pools", "status": "Not Implemented", "path": "benchmarks/"},
]


def main():
    OUT.parent.mkdir(parents=True, exist_ok=True)
    ids = [c["id"] for c in CAPS]
    assert len(ids) == len(set(ids)), "Duplicate capability ID detected!"
    payload = {
        "schema_version": "1.0.0",
        "updated_at_utc": "2026-12-16T01:15:00Z",
        "total_capabilities": len(CAPS),
        "capabilities": CAPS,
        "benchmarks": BENCHES,
    }
    OUT.write_text(json.dumps(payload, indent=2) + "\n")
    print(f"[seed_capabilities] Wrote {len(CAPS)} capabilities & {len(BENCHES)} benchmarks -> {OUT}")


if __name__ == "__main__":
    main()
