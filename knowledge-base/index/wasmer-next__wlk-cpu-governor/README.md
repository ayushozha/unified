# Crate Index: `wlk-cpu-governor` (`vendor/wasmer-next/wlk/crates/cpu-governor`)

- **Source tree:** `wasmer-next` · **Files:** `7` · **Lines:** `956` · **Functions:** `43` (`14` public)

| File | Lines | Fns (`pub`) | Hazard / Capability Flags | Summary |
| --- | ---: | ---: | --- | --- |
| `src/cgroup.rs` | 135 | 8 (5) | — | The pool's cgroup v2 directory. |
| `src/cpus.rs` | 43 | 2 (2) | — | The kernel's CPU list format, such as `0-3,8`. |
| `src/governor.rs` | 123 | 6 (3) | — | The control loop. |
| `src/lib.rs` | 39 | 3 (0) | — | Runs CPU worlds on the spare cores and memory of a GPU node without taking |
| `src/main.rs` | 131 | 5 (0) | — | `wasmer-rolloutd`: prints or enforces the CPU worlds' share of a GPU node. |
| `src/plan.rs` | 182 | 5 (2) | `panics` | Decides what the pool may use. Pure: no clock, no files. |
| `src/topology.rs` | 303 | 14 (2) | — | What the machine has and which CPUs its GPUs depend on. |
