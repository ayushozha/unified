# ENG-19 · Map host buffers into guest memory without copying

A host can now hand a guest a large array by remapping its pages into the guest's linear memory instead of copying it. This works on macOS arm64 with copy-on-write memories. Everything else returns a typed `Unsupported` error.

| Area | Status | Finding | Verification |
| --- | --- | --- | --- |
| Memory and mmu safety | MITIGATED (MEDIUM) | Pages are remapped into the guest reservation with mach_vm_remap FIXED|OVERWRITE. | Grants are bounds-checked against the current memory length under the state lock and must not overlap a live view. Releasing a shared view replaces its range with fresh zero pages. Dropping a memory with a live shared view detaches it before the SEC-23 zero-on-drop scrub, so host pages are never zeroed (test dropping_memory_with_a_live_shared_view_never_scrubs_host_data). The guest keeps valid pages if the host frees its buffer first (test guest_keeps_valid_pages_after_the_host_frees_its_buffer). Darwin ri_phys_footprint and RSS count a shared page once per mapping, so after a full guest read both rise by the full size even though no new physical page exists; the fan-out probe's system-wide internal page count rose by about 81 MB for 16 x 256 MiB mapped worlds versus 6.46 GB for copies (noisy, other processes allocate). |
| Determinism and branch isolation | MITIGATED (LOW) | Snapshots, forks and rewinds see a view as ordinary memory or are refused. | Read-only views are copy-on-write and freeze at grant time; host writes after the grant are not seen, guest writes never reach the host (test read_only_view_never_writes_the_host_and_freezes_at_grant). A read-only view survives snapshot, fork and rewind with normal CoW results (test read_only_view_survives_snapshot_fork_and_rewind). While any shared read-write view is live, snapshot_cow, LinearMemory::copy, rewind_from and rewind_dirty_from return MemoryError::UnsupportedOperation; they work again after release. |
| Security and escape surface | MITIGATED (MEDIUM) | New unsafe host API that maps host pages into a guest. | map_host_view is unsafe and documents that the caller must keep the host range valid; the guest only addresses its own linear memory, so out-of-bounds guest reads still trap (bench check) and out-of-range grants return HostViewError::OutOfBounds. Every unsafe block has a SAFETY comment. No unwrap or panic on guest-controlled values. A shared view lets the host and guest race on the same pages by design; this is the caller's choice and is documented. Read-only views are not write-protected: a guest write lands in a private copy. Strict write protection was rejected because a WASIX host call writing into such a range would fault inside the host. |
| Cross platform parity | MITIGATED (MEDIUM) | macOS arm64 only. | On every other OS map_host_view returns HostViewError::Unsupported with a message naming the memfd follow-up. cargo check -p wasmer-vm --target x86_64-unknown-linux-gnu passed. The aarch64-unknown-linux-gnu check could not run because the blake3 build script needs a cross C compiler that is not installed. No Linux runtime numbers. |
| Compiler tier compatibility | SAFE (LOW) | Change is in the memory backing, not generated code. | Measured with Cranelift. Guest code reads mapped pages like any other linear memory; LLVM and Singlepass were not run. Memory style matters for speed, not correctness: with Dynamic zero-guard memories Cranelift keeps bounds checks and the guest sum is about 20% slower. |
| Api and abi stability | SAFE (LOW) | Additive only. | New types HostViewAccess, HostViewGrant, HostViewError, host_view_landing_offset and methods CowLinearMemory::{map_host_view, release_host_view, live_shared_host_views}, re-exported from wasmer_vm and wasmer_engine. No existing signature changed. snapshot_cow and rewind now return an error only while a shared view is live, which no existing caller can create. C API and WASIX imports are unchanged. |
| Hot path latency impact | MITIGATED (LOW) | Existing paths gain one empty-Vec check. | snapshot_cow and rewind_using now call refuse_if_shared, a scan of an empty Vec when no views exist. The existing 8 CoW/pool tests, world_slot_multiplexer (6), artifact_cache_dag_and_security (6), cow_vfs_fd_quotas_and_diff (5) and persistent_world_images (4) all passed. The new path itself loses to a warm-destination memcpy on 'transfer plus first full guest pass' (about 2-2.6x at 64 MiB and 1 GiB) because each first touch of a 16 KiB page takes a soft fault. |
| Clean revertability | SAFE (NONE) | One focused branch. | Use git revert -m 1 <merge_sha> after a non-fast-forward merge. The reverse of the full branch diff applied cleanly to the branch tip in a spare index and produced the base tree. |

## Tests run

- `cargo +nightly test -p wasmer-vm --lib`: passed. 93 passed, including the 8 existing CoW and pool tests and 9 new host view tests.
- `cargo +nightly test -p wasmer-engine --features sys,cranelift,wat --test world_slot_multiplexer`: passed. 6 passed.
- `cargo +nightly test -p wasmer-engine --features sys,cranelift,wat --test artifact_cache_dag_and_security`: passed. 6 passed.
- `cargo +nightly test -p wasmer-engine --features sys,cranelift,wat --test cow_vfs_fd_quotas_and_diff`: passed. 5 passed.
- `cargo +nightly test -p wasmer-engine --features sys,cranelift,wat --test persistent_world_images`: passed. 4 passed.
- `cargo +nightly check -p wasmer-vm --lib --target x86_64-unknown-linux-gnu`: passed. Builds; the Linux Unsupported path compiles.
- `cargo clippy -p wasmer-vm --lib --tests (unified-ci nightly toolchain) and check host_view lines`: passed. No diagnostics left on host_view.rs, its tests or the cow_memory.rs lines changed.
- `cargo clippy for benchmarks/host-views`: passed. One style warning left (chunks_exact with a constant size could use as_chunks); no errors.
- `rustfmt 1.99 --edition 2024 --check on host_view.rs, host_view/tests.rs and benchmarks/host-views/src/main.rs`: passed. Clean. world_slot.rs and cow_memory.rs were not clean on the base commit; only the changed lines were formatted.
- `benchmarks/host-views/run.sh`: passed. All 24 bench checks passed: SHA-256 parity, exact sums, result parity, 64-byte alignment, out-of-bounds trap, read-only isolation, snapshot refusal, use-after-release zeros.

## Not checked

- Linux runtime behaviour and Linux arm64 build (missing cross C compiler).
- LLVM and Singlepass compilers.
- Ruff is not installed on this Mac, so the two Python scripts were not linted.
