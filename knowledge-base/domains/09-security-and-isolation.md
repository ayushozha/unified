# Domain 09 — Security, Fault Containment & Isolation (`SEC-01..23`)

## 1. Read First
- `vendor/wasmer-engine/lib/engine/src/entities/store/mod.rs` (`Store::interrupter()`)
- `vendor/wasmer-engine/lib/vm/src/trap/` (signal & trap recovery)
- `vendor/wasmer-next/wlk/crates/policy/`
- `benchmarks/rl-bench/bench3_stability_and_cheating.py` & `bench4_locked_servers_and_crashes.py`

## 2. Core Invariants
- **Zero Neighbor Corruption (`SEC-01`, `SEC-06`, `SEC-07`, `SEC-11`):** Out-of-bounds pointers, stack overflows, `unreachable` panics, C-extension segfaults, CPU-bound infinite loops (`ENG-17` `TrapCode::OutOfFuel`), and stalled/atomic-waiting threads (`SEC-06` `Store::interrupter()`) inside one sandbox must trap cleanly without crashing the host worker or altering a single byte in sibling sandboxes or parent CoW snapshots (`25 / 25` hostile fault/loop/atomic-wait attacks + live CPython `while True:` loops verified in `records/ENG-17/02-experiment-and-benchmark.json`).
- **Deterministic VFS & Descriptor Quota Containment (`SEC-18`):** `wasmer_engine::VfsResourceQuota` (`max_open_fds`, `max_single_file_bytes`, `max_overlay_bytes`, `max_overlay_entries`) enforces pre-allocation caps inside `CowOverlayVfs` (returning WASI `EMFILE = 33`, `EFBIG = 22`, and `ENOSPC = 51`), charges `nlink == 0` unlinked-while-open files until final `fd_close`, and reclaims 100% of quota bytes on `unlink`/`ftruncate`/`close`/`rewind` (`records/CHK-21/02-experiment-and-benchmark.json`).
- **Unprivileged Host Execution (`SEC-12`, `SEC-22`):** Everything must operate inside non-root Slurm (`Apptainer`), restricted Kubernetes pods (`PodSecurity=restricted`), and macOS `sandbox-exec` without `/dev/kvm` or privileged Docker sockets.
