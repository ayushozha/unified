# CHK-12b · Run real Python forks on private Linux images

## Inspect the current path

Private main 81d8d91 in `benchmarks/omniworld/engine/src/py_vm.rs` lines 2330–2676, and local lines 2256–2596, allocate a zeroed working heap with `Memory::new_cow` before instantiation and then copy the entire Linux snapshot into that unrelated mapping. That bypasses the new Linux view identity check. The same allocation happens in the fallible fork used for store budget checks. `vendor/wasmer-engine/lib/engine/src/backend/sys/entities/memory/mod.rs` lines 58–83 already derives the style from store tunables. The public `Memory::from_cow` and `CowLinearMemory::from_snapshot` already attach the correct reservation and guard. PR 7 established the copy-on-write store. PR 8's persistent loader discussion concerns archived modules. No competing fork patch emerged from the private PR or Linear searches. EDGE-1991 addresses an unrelated gateway.

## Chosen approach

Extend the existing pool's fork allocator, using the store's style and the exact snapshot. Use shared images only for Linux modules without an automatic start function and correctly sized memories. For a group, inspect the actual modules to instantiate. Do not expose a preloaded heap to a start function that expects zero-initialized memory. Instantiation writes data segments even when no guest function runs, so still rewind before restoring globals and the table. Keep normal boot, memory growth, original macOS mapping behavior, and the existing fallible budget path. Do not map over a live VM's published pointer. Keep serialized and cross-tenant restore outside this change.

## Verification scope

Test these paths with the stock digest-checked WASIX Python, SQLite, a paused generator, deterministic random values and private files. Exercise branches with different writes, a no-start import case, ordinary fallback and store cleanup. Run the same operations on the previous blank allocation and the new image, with live and changed memory readings and separate timing for fork, restore and the next verified turn. Use fresh offline Linux guests. Cross-architecture emulation is useful for behavior only. A locally virtualized result does not set the production cluster SLO.

## Revised before implementation

Inspecting the Wasm sections found an automatic start section in the stock interpreter and all 238 local extension binaries. Limiting sharing to modules without startup code would bypass the target workload. Instead, retain the already known nonzero runs as part of each frozen image. Zero those ranges in the new private view **before** handing memory to any module. Leave holes zero, cap the list and over-zero any excess fragmented tail. A compact child can be shorter than its backing file, so clip all ranges to the child's visible size. This first fork does pay for private writes. After instantiation discard them along with the module's initialization writes to reveal the exact original snapshot. Keep the normal allocator for unsupported platforms or unrelated sizes.

This design avoids changing the address or replacing a live mapping. It also avoids a second scan or a [filesystem-dependent hole search](https://man7.org/linux/man-pages/man2/lseek.2.html). Test an actual automatic start function that records the value it saw, clipped ranges, fragmentation, zero-on-drop and cold creation time as well as restored state.

## Follow-up on memory after release

After eight child instances were reclaimed, the process still held about 100 MiB above its initial proportional set size in both allocation modes. The live instance count alone cannot tell us whether repeated groups grow that figure. The existing `py_vm/reclaim.rs::recycle` checks fitted models and store occupancy. Extend the stock Python and SQLite tests with 32 groups of eight forks, compare parent and child states, live objects, table use and slot capacity, then probe [glibc allocator retention](https://man7.org/linux/man-pages/man3/malloc_trim.3.html) once. Keep the probe outside the measured path. This test is specific to Linux with glibc.
