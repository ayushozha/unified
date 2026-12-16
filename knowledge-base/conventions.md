# Engineering, Benchmarking & Git Conventions

## 1. Runtime & VM Code Standards (`vendor/wasmer-engine` & `vendor/wasmer-next`)

1. **Zero Guest-Triggered Panics:** Host runtime paths reachable by guest WebAssembly (`syscalls`, `LinearMemory::grow`, `Table::grow`, `snapshot`, `restore`, `interrupter`) MUST return typed `Result<_, Err>`—never `unwrap()` or `expect()` on guest-controlled indices, sizes, or pointers.
2. **Unsafe Blocks Must State Exact Invariants:** Every `unsafe { ... }` block touching `VMMemoryDefinition`, `VMGlobalDefinition`, `VMTableDefinition`, `mach_vm_remap`, or `mmap` must carry a `// SAFETY:` comment explaining pointer validity, alignment, aliasing/exclusivity (`StoreMut` borrow), and lifetime (`StoreObjects::keep_alive`).
3. **Preserve Upstream Public APIs:** Add new capabilities via additive methods/traits (e.g., `Instance::snapshot_mutable_globals`, `Tunables::max_table_elements`) rather than breaking existing signatures, keeping blast radius localized and merges/reverts clean.
4. **Compiler Priority Discipline:** Always test new engine features under `Cranelift` first; verify `Singlepass` and `LLVM` impact whenever touching `wasmer-types`, `VMOffsets`, `VMContext`, or `wasmer-compiler`.

## 2. Benchmark & Experiment Standards

1. **Uncontested Hardware Execution:** Run performance measurements sequentially on idle cores—never overlap Cargo builds or competitor suites during timed trials.
2. **Report Full Distributions, Not Just Best Runs:** Record cold vs. warm startup, `p50`, `p95`, `p99`, and `mean`, plus sample size `N`.
3. **Dual Memory Metrics on macOS (`phys_footprint` + `RSS`):** Always query Darwin `proc_pid_rusage(RUSAGE_INFO_V2)` for both `ri_phys_footprint` and `ri_resident_size` (`RSS`). Measure standby CoW delta separately from post-mutation dirty-page delta, and isolate stages if prior allocations could trigger background macOS memory compression.
4. **Cryptographic Determinism Verification:** Any checkpoint/branch/rewind test must assert SHA-256 parity across live application state (heap objects, DB uncommitted transactions, generators, files, and RNG state) after divergent mutations and rewinds.
5. **Unmodified Binary Hash Proof:** Any benchmark claiming unmodified WASIX compatibility (`LNG-17` / `CHK-02` / `CHK-04`) must log the SHA-256 digest of the executed `.wasm` / `.so` binary and verify it equals the stock upstream artifact byte-for-byte.

## 3. Atomic Commit & PR Conventions

- **Branch naming:** `feat/<id-lowercase>-<short-slug>` or `fix/<id-lowercase>-<short-slug>` (e.g., `feat/chk-02-internal-globals`).
- **Worktree path:** `~/Desktop/01 Wasmer/unified/YYYY-MM-DD-<id-lowercase>-<short-slug>`.
- **Commit prefixes:** `docs(<id>):`, `feat(<id>):`, `fix(<id>):`, `test(<id>):`, `bench(<id>):`, `docs(memory):`.
- **Merge strategy on `ayushozha/unified`:** Merge via non-fast-forward merge commit (`gh pr merge --merge`, **never** `--squash` if you want granular per-step commit history preserved, **and** `--merge` creates a single clean merge parent `M` so `git revert -m 1 M` reverts the entire sub-feature PR in one atomic command!).
