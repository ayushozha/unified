# Forge-1M — Reproduction & File Guide

- `guest/io.h`, `guest/forge_arm.c`, `guest/build_guest.sh` — Zero-import 3D 7-DOF Franka Panda contact-physics + `14->8->6` neural residual force-impedance guest (`forge_arm.wasm` with `SIMD128`, `forge_arm_scalar.wasm` scalar).
- `capi_bench.c` — C-API benchmark comparing `~/.wasmer` (`7.4.2`) vs. `wasmer-next` (`8.0.0-alpha.1`) `libwasmer.dylib` (`Static` ceiling probe + `1,000,000`-episode pooled sweep).
- `src_shared/forge_runner.rs`, `runner-v7/`, `runner-v8/` — Identical 1,000,000-simultaneous-live-instance Rust runners for Current Wasmer (`7.5.0`) and Wasmer 8 (`wasmer-engine 8.0.0-alpha.2`) with `ArenaDynamicTunables` and out-of-bounds Wasm trap verification.
- `verify_physics.py` — Independent double-precision NumPy 3D SE(3) kinematics & central-difference Jacobian verification (`2.53e-9` max error) + cross-version hash assertion.
- `results/` — Raw JSON measurements (`capi_v7.json`, `capi_v8.json`, `v7_cranelift_train.json`, `v8_cranelift_train.json`, `v7_cranelift_scalar.json`, `v8_cranelift_scalar.json`, `v7_singlepass_bench.json`, `v8_singlepass_bench.json`, `v8_unbranched_ablation.json`, `verification_summary.json`).
- `Forge-1M-Wasmer7-vs-Wasmer8-Report.md` & `Forge-1M-Wasmer7-vs-Wasmer8-Report.pdf` — Complete two-page report.
