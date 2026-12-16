# Forge-1M: 1,000,000 3D Robotic Arms Trained in Live Wasmer Sandboxes — Current Wasmer (v7) vs. Wasmer 8 (`wasmer-next`)

**Date:** December 15, 2026 · **Hardware:** Apple M3 Max (16 CPU cores, 64 GiB RAM, macOS arm64, `16 KiB` OS page size)  
**Runtimes Tested:** Current Wasmer (`7.4.2` C API / `7.5.0` Rust Engine, Cranelift `0.136.5`) vs. Wasmer 8 (`wasmer-next` `8.0.0-alpha.1` C API + WLK `0.0.2` / `wasmer-engine` `8.0.0-alpha.2`, Cranelift `0.139.0-rc.1`)

---

## 1. Executive Summary — Five Headline Findings

1. **1,000,000 simultaneously resident live sandboxes run in `<9 GiB` RAM on one laptop:** Using custom dynamic-memory arena tunables (`MemoryStyle::Dynamic` with `0` guard bloat + `16 KiB` Apple Silicon demand-paging), **1,000,000 live `Instance` objects** boot in **`1.22 seconds` on Wasmer 8 (`818,271` sandboxes/sec, `1.22 µs`/sandbox)** — **`31.8%` faster than Wasmer 7 (`1.79 s`, `558,310`/sec)** — while consuming only **`6.0–8.9 GiB` total RSS (`6.1–9.1 KiB` physical RAM per live sandbox)** with hardware-verified out-of-bounds traps.
2. **Critical default C-API bottleneck uncovered in BOTH Wasmer 7 and Wasmer 8 (`16,320`-instance ceiling):** Out-of-the-box `BaseTunables` (`wasm_engine_new()`) hardcodes `MemoryStyle::Static` (**`8 GiB` virtual reservation per instance**), even when a guest declares `--max-memory=65536` (`1` fixed `64 KiB` page). On 47-bit `arm64` virtual memory (`128 TiB`), a single process crashes at **`16,324` instances in Wasmer `7.4.2`** and **`16,320` instances in Wasmer `8.0.0-alpha.1`**. Switching fixed-max memories (`<=64 MiB`) to `Dynamic` in Wasmer 8 removes this `16k` wall immediately.
3. **Wasmer 8 (`Cranelift 0.139`) executes 1M dynamic-memory sandboxes `24.2%` faster (`+31.9%` throughput) than Wasmer 7:** Under bounds-checked `Dynamic` memory, a full 1,000,000-robot 3D physics sweep drops from **`8.25 s` (Wasmer 7) → `6.25 s` (Wasmer 8)** (`159,908` episodes/sec; `55.35M` 3D contact substeps/sec), cutting full 20-generation 1M-agent RL training wall time from **`67.48 s` → `59.39 s`**. In pooled `Static`-memory C-API mode (`1,024` pooled instances running `1,000,000` episodes), both runtimes tie at **`3.49 s` (`286.5k` episodes/sec; `93.7M` 3D substeps/sec)**, while Wasmer 8 instantiates `1,000` `Static` instances **`17.5%` faster (`11.49 ms` vs. `13.92 ms`)**.
4. **Real 3D 7-DOF Physical AI task converges from `25.21% → 98.21%` across 1,000,000 arms (`94.33%` on 1M unseen stress cells):** Across 100 Sim-to-Real Chaos Regimes (`0.15–1.50 kg` payload, `0.22–0.92` friction, `2–8.5 N` mid-air slap, `12 ms` motor lag, `±5.2 mm` camera error vs. a **`2.5 mm` hole tolerance**), `174`-weight neural force-impedance policies trained over **`9.50M` episodes (`3.74 billion` 200 Hz 3D contact substeps)** cut median assembly time from **`160` → `89` steps** and peak wrist contact force from **`24.22 N` → `14.12 N`**.
5. **100% bitwise determinism across 1,000,000 agents + Contact Branching cuts part-crush faults by `48%`:** Wasmer 7 and Wasmer 8 produce **identical 64-bit hashes at every single checkpoint across all 1,000,000 sandboxes** (`0x42bdf7fcc3a57748` at Gen 0 → `0x522f0d8953a293f2` at Gen 20), and `Singlepass` vs. `Cranelift` match to the exact bit. Wasmer's `<150 ns` in-memory contact branching (`fork` at socket approach) cuts `>25 N` part-crush faults by **`48.0%` (`14,642 → 7,620`)**, eliminates **`21.8%` of remaining failures**, and finishes training **`28.6%` faster (`59.39 s` vs. `83.15 s`)** than flat unbranched rollouts.

---

## 2. Architecture & Experiment Setup (`Forge-1M`)

- **What Changed in Wasmer 8 (`wasmer-next`):** Splits the monolithic Wasmer 7 repo into (1) **`wasmerio/wasmer-engine` (`8.0.0-alpha.2`)** with Cranelift `0.139.0-rc.1`, pre-computed `VMOffsets` in `InstanceAllocator`, validated `Pages`, `SharedStore` synchronous slices, and signal-free `baremetal` traps; and (2) **`wasmerio/wasmer-next` (`8.0.0-alpha.1`)** built on the engine-free **Wasmer Lightweight Kernel (`WLK 0.0.2`, 22 crates)** + WIT-generated `wasixv2` ABI + `wasix-v1-adapter`.
- **3D 7-DOF Robotic Workcell Guest (`forge_arm.wasm`, `50 KB`, zero imports):** Franka Panda 3D Modified-DH forward kinematics + `6×7` geometric Jacobian (`2.53e-9` max error vs. double-precision NumPy finite differences), operational-space spring-damper control, `12 ms` actuator lag buffer, Coulomb grip-slip physics, `85 mm` barrier wall, mid-flight lateral slap, and a `30 mm`-deep, `2.5 mm`-clearance chamfered socket with `25 N` crush cutoff. All stack, state, and `14→8→6` (`174`-weight) neural policy fit inside the first **`16 KiB` hardware page `[0..16,384)`** (guarded by per-instance sentinel `0x5A170000 ^ id` at byte `16,380` and verified out-of-bounds Wasm traps at byte `65,536`).
- **Distributed RL Loop (`1,000,000` Live Sandboxes across 16 CPU Workers):** `100` Sim-to-Real Chaos Regimes (`10` mass tiers × `10` friction/slap tiers, `10,000` live sandboxes per regime). Each generation runs `24` mirrored antithetic Natural-ES directions + line search + MAP-Elites neighbor migration across live resident sandboxes, with full `1,000,000`-sandbox synchronous barriers every 4 generations plus a `1,000,000`-episode unseen out-of-distribution (`+10%` mass up to `1.65 kg`, `±5.6 mm` vision error) test.

---

## 3. Head-to-Head Runtime & Compiler Benchmarks (`1,000,000` Agents)

| Benchmark Dimension (16 Threads · Apple M3 Max) | Current Wasmer (`7.4.2` / `7.5.0`) | Wasmer 8 (`8.0.0-alpha.1/2`) | Wasmer 8 Delta |
| --- | --- | --- | --- |
| **C-API Default (`Static` 8 GiB cage) 1-Process Max Instances** | `16,324` instances *(hits 128 TiB VM limit)* | `16,320` instances *(hits 128 TiB VM limit)* | Same OS VM cap (`BaseTunables`) |
| **C-API Default `1,000`-Instance Boot Latency** | `13.92 ms` (`13.9 µs`/inst) | **`11.49 ms` (`11.5 µs`/inst)** | **`17.5%` faster boot** |
| **C-API Pooled `1,000,000`-Episode Sweep (`Static` bounds)** | `3.494 s` (`286,213` eps/s · `93.6M` substeps/s) | **`3.491 s` (`286,490` eps/s · `93.7M` substeps/s)** | Parity (`0x32f087e190188251` exact match) |
| **Rust `1,000,000` Simultaneous Live Instances — Compile (SIMD)** | `10.71 ms` | **`9.40 ms`** | **`12.2%` faster compile** |
| **Rust `1,000,000` Simultaneous Live Instances — Boot Time** | `1.791 s` (`558,310` inst/s) | **`1.222 s` (`818,271` inst/s · `1.22 µs`/inst)** | **`31.8%` faster (`+46.6%` rate)** |
| **Rust `1,000,000` Live Instances — Active Total RSS** | **`6.01 – 7.29 GiB` (`6.1–7.5 KiB`/inst)** | **`8.42 – 8.92 GiB` (`8.6–9.1 KiB`/inst)** | Both `<9 GiB` for **1M live sandboxes** |
| **Rust `1,000,000` Live Sweep (`Cranelift SIMD128`, Dynamic)** | `8.248 s` (`121,240` eps/s · `42.0M` substeps/s) | **`6.254 s` (`159,908` eps/s · `55.4M` substeps/s)** | **`24.2%` faster (`+31.9%` throughput)** |
| **Rust `1,000,000` Live Sweep (`Cranelift Scalar`, Dynamic)** | `8.542 s` (`117,069` eps/s) | **`6.345 s` (`157,604` eps/s)** | **`25.7%` faster** (`0x42bdf7fcc3a57748`) |
| **Rust `1,000,000` Live Sweep (`Singlepass Scalar`, Dynamic)** | `210.83 s` (`1.19 ms` compile · `674k` inst/s) | `246.75 s` (`1.51 ms` compile · **`763k` inst/s**) | `Singlepass` lacks `arm64` SIMD; **`33–39×` slower** runtime than Cranelift |
| **Full 20-Gen `1,000,000`-Agent Training Wall Time (`9.5M` eps)** | `67.48 s` | **`59.39 s`** | **`12.0%` faster end-to-end** |

---

## 4. `1,000,000`-Agent Physical AI Learning Curve & Contact-Branching Ablation

| Checkpoint / Test (`1,000,000` Live Robots) | Solved Robots (Branched) | Solve % | Median Steps | Mean Peak Force | Drops / Wall / Crush (`>25N`) | Unbranched Ablation Solve % (Crush Faults) | 1M-Agent Hash (Wasmer 7 == Wasmer 8) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| **Gen 00 (Untrained)** | `252,121` | **25.21%** | `160` *(cap)* | `24.22 N` | `76,037` / `646,994` / `0` | `22.28%` (`3` crush · `54,169` timeout) | `0x42bdf7fcc3a57748` ✅ |
| **Gen 04** | `837,291` | **83.73%** | `130` | `11.73 N` | `60,018` / `58,820` / `5` | `80.73%` (`4,272` crush) | `0xd6e06fc35c50688c` ✅ |
| **Gen 08** | `958,083` | **95.81%** | `107` | `12.30 N` | `18,575` / `16,782` / `453` | `93.86%` (`8,687` crush) | `0x2b408ed6d357a108` ✅ |
| **Gen 12** | `970,961` | **97.10%** | `96` | `13.31 N` | `0` / `2,815` / `2,357` | `96.51%` (`12,383` crush) | `0xdcb385a30d4405a0` ✅ |
| **Gen 16** | `975,938` | **97.59%** | `92` | `13.87 N` | `9,224` / `3,718` / `5,155` | `97.06%` (`18,586` crush) | `0xf450624db23179c7` ✅ |
| **Gen 20 (Trained)** | **`982,148`** | **98.21%** | **`89` (`1.78s`)** | **`14.12 N`** | `2,489` / `1,189` / **`7,620`** | `97.72%` (**`14,642` crush** · `98` steps · `83.2s`) | `0x522f0d8953a293f2` ✅ |
| **1M Unseen OOD Stress** | **`943,327`** *(from `223,818`)* | **94.33%** *(from `22.38%`)* | `95` | `14.68 N` | Generalizes to `1.65 kg` & `±5.6 mm` | `93.48%` *(from `18.99%`)* | Identical on v7 & v8 ✅ |

---

## 5. Actionable Product & Engineering Takeaways for Wasmer 8 & B2B GTM

1. **Ship `DenseTunables` in Wasmer 8 C/Rust/Python SDKs:** Auto-select `MemoryStyle::Dynamic { offset_guard_size: 0 }` whenever a module sets `max_memory <= 64 MiB` (or expose `wasm_config_set_memory_style`), unlocking **1,000,000+ single-process sandboxes** out of the box instead of hitting the `16,320`-instance `8 GiB`-cage ceiling.
2. **Default RL & Physical AI workloads to `Cranelift` (never `Singlepass`) on `arm64`:** `Cranelift 0.139` in Wasmer 8 compiles in `9.4 ms` while running floating-point physics/neural loops **`39×` faster** than `Singlepass` and supporting `SIMD128`.
3. **B2B Proof Positioning:** Use `Forge-1M` (`1,000,000` live 3D robotic sandboxes in `<9 GiB` RAM, `818k` boots/sec, `<150 ns` contact branching, bitwise cross-compiler/cross-version determinism) alongside the Python/`pandas` vs. Monty benchmark as our two flagship technical proof points.
