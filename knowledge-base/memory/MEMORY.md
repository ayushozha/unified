# Active Agent Memory Index (`MEMORY.md`)

Fast-loading verified facts for coding agents working in `ayushozha/unified`. Read these before designing or editing runtime code.

| Card | Core Fact / Invariant |
| --- | --- |
| [mem-001-upstream-isolation.md](mem-001-upstream-isolation.md) | **Zero `wasmerio/*` contact:** Only push/PR to `ayushozha/unified`. Merge every sub-feature via its own non-FF PR (`--merge`) so `git revert -m 1` cleanly reverts it. |
| [mem-002-internal-wasm-globals.md](mem-002-internal-wasm-globals.md) | **Unmodified WASIX fork invariant:** Stock `python313.wasm` stores `mimalloc` TLS heap pointers in non-exported mutable globals (`#24`, `#215`). Snapshots MUST save/restore all local mutable `VMGlobal`s on an `Instance`, not just exported globals. |
| [mem-003-store-and-instance-scaling.md](mem-003-store-and-instance-scaling.md) | **Scaling past 10k worlds:** Default `Static` memory caps processes at `16,320` instances (`8 GiB` cage); default `Tunables::max_table_elements` (`1,000,000`) caps `12,816`-table CPython at `78` instances/Store; eager `VMInstance` costs `~3.1 MB` vs `~1–14 KB` for CoW world-slot multiplexing. |
| [mem-004-compiler-selection.md](mem-004-compiler-selection.md) | **Compiler trap:** `Singlepass` lacks `arm64` SIMD and runs `scikit-learn` `7.7x` slower and 3D physics `33x` slower than `Cranelift`. Always default CPU RL/Python workloads to `Cranelift` (+ file-backed Mach-O/ELF cache from `17118add9a`). |
| [mem-005-macos-vs-linux-cow.md](mem-005-macos-vs-linux-cow.md) | **CoW platform split:** macOS `arm64` (`16 KiB` pages) uses `mach_vm_remap(copy=TRUE)` (`31.6 µs` rewind); Linux (`4 KiB` pages) needs sealed `memfd` (`MAP_PRIVATE`) + `UFFDIO_WP` / `pagemap` dirty-page tracking (`CHK-11`/`CHK-12`). |
| [mem-006-memory-telemetry.md](mem-006-memory-telemetry.md) | **Honest RAM measurement:** Always log both Darwin `ri_phys_footprint` and `RSS` in a clean process (before multi-GB teardowns trigger background compression), separating standby CoW KB/world from post-mutation KB/world. |
| [mem-007-funcref-table-snapshots.md](mem-007-funcref-table-snapshots.md) | **Symbolic `FuncRef` table invariant (`CHK-03`):** Never copy raw `VMFuncRef` pointers across `Instance`s/`Store`s; resolve symbolically via `(instance_ordinal, FunctionIndex)`, sync inline `VMContext` `fixed_funcref_anyfuncs`, and credit shrunk slots back to `StoreObjects::table_elements`. |
