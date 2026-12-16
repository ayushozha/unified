# Domain 04 — Deterministic Execution, Virtual FS & Virtual Network (`DET-01..12`)

## 1. Read First
- `vendor/wasmer-engine/lib/engine/src/entities/cow_vfs.rs` (`CowOverlayVfs`, `VfsBaseLayer`, `VfsResourceQuota`, `WorldStateDiff`)
- `vendor/wasmer-next/wlk/crates/vfs-overlay/`, `vfs-mem/`, `vfs/`
- `vendor/wasmer-next/wlk/crates/vnet-switch/`, `vnet/`
- `vendor/wasmer-next/wlk/crates/record/` & `trace/`

## 2. Core Invariants
- Guest code must never read host wall-clock time (`clock_time_get` must read per-world virtual monotonic clock) or unseeded OS entropy (`random_get` must read seeded per-world PRNG) when deterministic replay (`DET-04`) is active.
- When branching for stochastic tree search (`MCTS` / `CHK-24`), re-seeding must be explicit (`fork(reseed=True)` mixes branch ID into PRNG while keeping replay deterministic given `(root_seed, branch_id)`).
- Virtual network sockets (`wlk-vnet-switch`) must route multi-sandbox HTTP/TCP frames purely in user-space memory (`0` host OS ports).
