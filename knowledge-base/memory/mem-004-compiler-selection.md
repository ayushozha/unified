# mem-004: Compiler Tier Selection (`Cranelift` vs `Singlepass` vs `LLVM`)

- **Measured fact:** On Apple M3 Max (`arm64`), `Singlepass` runs `Forge-1M` 3D SIMD robotics **`33.7x` slower** (`210.8 s` vs `6.25 s`) and WASIX Python `scikit-learn` **`7.7x` slower** (`24.7 s` vs `3.20 s`) than `Cranelift 0.139`.
- **Action:** Default all RL, Python, and numerical workloads to `Cranelift` paired with PR `#196` (`17118add9a`) file-backed Mach-O `.wasmu` deserialization (`8.33 ms` warm load for `18.09 MB` CPython).
