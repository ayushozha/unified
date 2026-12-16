# ENG-06 Research — Compiler Optimization & Default Priority Across `wasmer-next` and `wasmer-engine`

## 1. Objective & Scope
- **Capability ID:** `ENG-06` (*Compiler optimization — Evaluate Cranelift, LLVM, and Singlepass defaults by workload*; `Needs Fixing -> Validated`)
- **Edge-Case Register Link:** `EC-06` (*`wasmer-next` falls back to `Singlepass` without LLVM / explicit `--features cranelift`, causing `7.7x` slower Python `scikit-learn` and `33–39x` slower `Forge-1M` 3D physics on `arm64`*)
- **Goal:** Audit every default compiler selection and feature-gating site across `vendor/wasmer-next` and `vendor/wasmer-engine`, fix all default priority and feature-reporting defects without breaking explicit `--singlepass` / `--llvm` / `--v8` overrides or `--no-default-features` minimal builds, and benchmark `Singlepass` vs `Cranelift` head-to-head across `Forge-1M` 3D robotics and unmodified `CPython 3.13 + SQLite 3.53 + NumPy 2.5.1 + scikit-learn 1.8.0`.

---

## 2. Codebase Audit — Exact Root Causes of `EC-06`

Inspecting `vendor/wasmer-next` and `vendor/wasmer-engine` uncovered four concrete defects in how default compilers and compiler capabilities are wired:

### Defect 1: `wasmer-cli` Omits `cranelift` from Default Cargo Features While Workspace `dev-dependencies` Enables `wasmer/singlepass`
- In `vendor/wasmer-next/lib/cli/Cargo.toml:31-37`, `[features] default` is:
  ```toml
  default = [
    "sys",
    "wat",
    "wast",
    "wasmer-artifact-create",
    "static-artifact-create",
  ]
  ```
  Unlike `wasmer-engine` (`sys-default = ["sys", "wat", "cranelift", "demangle"]`), `wasmer-c-api` (`default = [..., "cranelift", ...]`), `wasmer-c-api-wasix` (`default = [..., "cranelift", ...]`), and `wasmer-sdk` (`features = ["cranelift"]` on all non-Windows native targets), `wasmer-cli` enabled **no compiler** in `default`.
- Meanwhile, `vendor/wasmer-next/Cargo.toml:264-269` hardcoded `"singlepass"` (not `"cranelift"`) in workspace `[dev-dependencies]` on Unix/macOS:
  ```toml
  [target.'cfg(not(target_os = "windows"))'.dev-dependencies]
  wasmer = { workspace = true, default-features = false, features = [
    "compiler",
    "singlepass",
    "sys",
  ] }
  ```
  And `vendor/wasmer-next/tests/wasmer-argus/src/argus/config.rs:41` also defaulted `--backend` to `Backend::Singlepass`.
- Consequence: Out-of-the-box `cargo build -p wasmer-cli` fails with `compile_error!("Either enable at least one backend...")`, while workspace builds/tests that unify `wasmer/singlepass` without explicit `--features cranelift` silently fall back to `Singlepass`! (Note: `vendor/wasmer-next/Makefile` already passes `--no-default-features` for Windows V8 builds and `wasmer-headless`, so adding `"cranelift"` to `wasmer-cli`'s `default` features fixes out-of-the-box Cargo builds while preserving `--no-default-features` single-backend and headless builds.)

### Defect 2: Priority Mismatch Between `BackendKind::default()` and `get_default_compiler_config()` in `wasmer-engine`
- In `vendor/wasmer-engine/lib/engine/src/backend/sys/entities/engine.rs:19-34`, `get_default_compiler_config()` prioritizes **`Cranelift -> LLVM -> Singlepass`**.
- In `vendor/wasmer-next/lib/cli/src/backend.rs:577-588`, `BackendType::enabled()` also prioritizes **`Cranelift -> LLVM -> Singlepass -> V8`**.
- However, in `vendor/wasmer-engine/lib/engine/src/backend/mod.rs:50-92`, `BackendKind::default()` (which `wasmer-c-api`'s `wasmer_backend_t::default()` delegates to!) ordered **`Cranelift -> Singlepass -> LLVM -> Headless`**, placing `Singlepass` *ahead* of `LLVM` whenever `cranelift` is disabled and `llvm + singlepass` are enabled.

### Defect 3: `Singlepass::supported_features_for_target` Falsely Claims `SIMD128` Support
- In `vendor/wasmer-engine/lib/compiler-singlepass/src/config.rs:172-175`:
  ```rust
  fn supported_features_for_target(&self, _target: &Target) -> Features {
      Features::default()
  }
  ```
- Because `Features::default()` (`vendor/wasmer-engine/lib/types/src/features.rs:112-132`) sets `simd: true`, `Singlepass` advertises full Wasm `SIMD128` support on every architecture—even though `Singlepass` (`vendor/wasmer-engine/lib/compiler-singlepass/src/codegen.rs:754, 6102`) implements **zero** `v128` SIMD operators (`WpType::V128 => unimplemented!()` panic on `v128` call parameters and `CompileError::Codegen("not yet implemented: ...")` on any SIMD instruction)!
- Setting `feats.simd(false)` in `Singlepass::supported_features_for_target` ensures:
  1. `wasmer-cli`'s `RuntimeOptions::get_backend_for_features` automatically excludes `Singlepass` for SIMD128 modules and gives an actionable suggestion (`"The singlepass backend does not support the required features for the Wasm module. You can use --cranelift instead"`) if `--singlepass` is passed explicitly.
  2. `EngineBuilder::new(Singlepass::default())` rejects SIMD128 modules cleanly during `wasmparser` validation instead of panicking or failing halfway through codegen.

---

## 3. Workload Trade-Off Evaluation (`Cranelift` vs `Singlepass` vs `LLVM`)

| Compiler Tier | Compile Speed | Runtime Throughput (`arm64`) | Wasm Feature Coverage | Recommended Role |
| --- | --- | --- | --- | --- |
| **`Cranelift 0.139` (Default)** | Fast (`~6–10 ms` on `forge_arm.wasm`; `~3.5–4.5 s` cold on `18.1 MB` `python313.wasm`, amortized to **`8.1 ms`** warm load via PR `#196` file-backed Mach-O `.wasmu`) | **High (`1.0x` baseline):** full `arm64` NEON `SIMD128`, SSA register allocation, instruction scheduling (`33–39x` faster than `Singlepass` on 3D physics; `5–8x` faster on Python/Cython numerical loops) | Full WASIX + RL feature set: `SIMD128`, `RelaxedSimd`, `Exceptions` (`__c_longjmp`, `__cpp_exception`), `TailCall`, `Threads`/atomics, `ReferenceTypes`, `MultiValue`, `ExtendedConst` | **Universal default** for `wasmer-cli`, `wasmer-engine`, `wasmer-c-api`, RL/world-model rollouts, and Python/ML sandboxes |
| **`LLVM`** | Slow (`10–30x` slower compile than `Cranelift`; requires external system `libLLVM-23`) | Highest peak AOT throughput (`~1.05–1.25x` over `Cranelift` on tight loops) | Full Wasm feature set | Optional AOT pre-compilation (`wasmer compile --llvm`) when external LLVM toolchain is installed |
| **`Singlepass`** | Fastest one-shot linear compile (`~1.2–1.5 ms` on scalar small modules; `~0.3–0.5 s` on large scalar modules) | **Severe numerical cliff (`7–39x` slower):** greedy stack/register emission with heavy spills and **no `SIMD128`** | Scalar Wasm only: lacks `SIMD128`, `Exceptions` (required by unmodified `python313.wasm` and C++ `.so` wheels!), `TailCall`, and host `MultiValue` returns | Explicit opt-in (`--singlepass`) for untrusted gas-metered scalar smart-contract compilation where linear `O(N)` compile-time DoS resistance matters more than execution speed |

---

## 4. Implementation Plan (Gates 2–5)

1. **`vendor/wasmer-engine`:**
   - Align `BackendKind::default()` in `lib/engine/src/backend/mod.rs` to `Cranelift -> LLVM -> Singlepass -> Headless` (matching `get_default_compiler_config()`).
   - Fix `Singlepass::supported_features_for_target` in `lib/compiler-singlepass/src/config.rs` to report `feats.simd(false)`.
   - Add unit tests covering `BackendKind::default()` priority and `Singlepass` vs `Cranelift` feature reporting.
2. **`vendor/wasmer-next`:**
   - Add `"cranelift"` to `[features] default` in `lib/cli/Cargo.toml` so `cargo build -p wasmer-cli` enables `Cranelift` out-of-the-box without requiring manual feature flags.
   - Switch workspace `[dev-dependencies]` in `vendor/wasmer-next/Cargo.toml:267` from `"singlepass"` to `"cranelift"`, and `tests/wasmer-argus/src/argus/config.rs` default backend to `Backend::Cranelift`.
   - Add unit tests in `lib/cli/src/backend.rs` verifying:
     - `RuntimeOptions::default()` selects `BackendType::Cranelift` ahead of `Singlepass` when both are compiled in;
     - explicit `--singlepass` (`singlepass: true`) still selects `BackendType::Singlepass`;
     - `get_backend_for_features` selects `Cranelift` on SIMD/exceptions modules and rejects explicit `--singlepass` on SIMD modules with a clean `--cranelift` recommendation.
3. **Gate 3 Head-to-Head Benchmark (`records/ENG-06/02-experiment-and-benchmark.json`):**
   - Measure `Singlepass` vs `Cranelift` head-to-head in `--release` mode on Apple M3 Max across:
     1. **`Forge-1M` 3D 7-DOF Robotic Arm Contact Physics** (`forge_arm_scalar.wasm` on `Singlepass` vs `forge_arm_scalar.wasm` and SIMD `forge_arm.wasm` on `Cranelift`: compile latency `ms`, `.wasmu` warm deserialize `ms`, `16,384`-sandbox parallel rollout wall `ms`, `episodes/sec`, `substeps/sec`, and bitwise determinism hash verification + SIMD rejection verification on `Singlepass`).
     2. **Real Numerical C/Python Workload** (both pure scalar/numerical Wasm matrix SVD + logistic-regression kernel AND unmodified `python313.wasm + NumPy 2.5.1 + scikit-learn 1.8.0 + SQLite 3.53.3` verifying why `python313.wasm`'s Wasm `Exceptions` + `SIMD128` `.so` wheels require `Cranelift` and fail on `Singlepass`, plus exact execution speedup!).
