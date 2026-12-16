# Domain 03 — Language Runtimes, Dynamic Wheels & CLI Tooling (`LNG-01..25`)

## 1. Read First
- `vendor/wasmer-next/lib/wasix/exec/src/abi.rs` & `dynamic.rs` (`GuestDynamicLinker`: `dl_open`, `dl_sym`, `dl_close`, `dl_next_init`)
- `vendor/wasmer-next/lib/package/` & `vendor/wasmer-next/wlk/crates/vfs-package/`
- `benchmarks/rl-bench/bench2_real_python_cliff.py` (WASIX CPython `3.13.15` + `numpy 2.5.1`, `scipy 1.18.0`, `scikit-learn 1.8.0`, `sqlite3 3.53.3`)

## 2. Core Invariants
- Enforce the **100%-Workload-Family Rule**: every target family (RLVR math/code grading, Data Science `pandas`/`DuckDB`/`sklearn`, Stateful `FastAPI`+`SQLite` app replicas, POSIX `bash`+`git`+`pytest` coding tasks) must run 100% inside WASIX without falling back to Docker.
- Dynamic `.so` wheels (`numpy`, `pandas`, `scipy`, `sklearn`, `pydantic-core`) attach as peer `Instance`s sharing linear memory and `__indirect_function_table`.
- Every unmodified-package test (`LNG-17`) must verify the `.wasm` and `.so` SHA-256 hashes match stock upstream artifacts.
