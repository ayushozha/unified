# RT-01o · Keep memory bounds warnings off the successful copy path

## Current behavior

Local `main` and `origin/main` both point to `2cff8de2` in `ayushozha/unified`. There is no separate production or integration branch. This experiment starts from that commit, independently of the earlier RT-01 work. The 15 cached Unified pull requests, local and remote branch names, capability register and engine index show no equivalent change. The Linear search found adjacent work on buffer sharing in RUN-25 and RUN-1156. ENG-19 remaps page-aligned arrays. This trial addresses ordinary checked host copies. It leaves the existing RT-01 status and its outstanding stdout parsing work unchanged.

All paths below are relative to `vendor/wasmer-engine`. On main, `lib/engine/src/backend/sys/entities/memory/mod.rs:247–310` implements `MemoryBuffer::read`, `read_uninit` and `write`. Each returns `Overflow` for addition overflow, logs a warning and returns `HeapOutOfBounds` for an address beyond the view, then on success uses the checked volatile copy. The three warnings currently have separate tracing callsites. `lib/engine/src/entities/memory/view/mod.rs:87–133` promises safe access during concurrent guest activity. Native `memory/copy.rs:1–29,66–176,184–305` accounts for alignment and uses volatile guest accesses. The earlier upstream change #142 optimized large copies. The cached alpha 5 release (#198, `073cda17`) has the same copy file and benchmark as Unified.

## Why measure this

The arm64 `best/memory_view` build uses the same native memory source as main. In a successful 24-byte read, 12 of 34 instructions inside `MemoryBuffer::read` set up or restore a 224-byte frame and spill the computed end. See `0x1000270b8–0x1000270d0` and `0x1000273a0–0x1000273b0`. Writes have the same prologue. The large warning path sits inside each function. Moving only the formatting to a cold helper may reduce register saves and stack traffic on common successful calls.

The earlier paired 256-byte read took 6.69 ns on main and 5.08 ns on alpha 5. The earlier official order measured 6.76 and 6.50 ns. The 139 instructions in `read_large` are identical after normalizing addresses. `benches/memory_view.rs:88–107` offsets the host buffer by one byte and reads at guest offset three. The actual host address modulo 64 is absent from these results. The copy peels a prefix to align the destination, so address placement could affect this comparison. No causal claim follows from those two runs.

## Design and expected impact

Follow the private `#[cold]` and `#[inline(never)]` helpers in `lib/engine/src/entities/store/async_.rs:238–270`. Use a local macro to generate a separate helper at each existing warning site. Pass only the requested length, end and capacity. Keep the existing literals, level, source module, branch order and error returns. Source line numbers can move. A shared tracing callsite would merge the two read events. Passing prebuilt formatting arguments would keep work and stack slots in the caller.

This affects native sys memory access for all compiler tiers, including views of shared memory. No public signatures, layouts, pointer access, guest load width, byte order, checks, lifetimes or code in the JS and V8 backends change. No new dependency, host cache or branch on a particular length. A cold function call may cost extra on a rejected range.

## Checks planned

- Use the existing `lib/engine/tests/memory.rs` shared/private setup. Exercise exact ends, empty copies, reads into uninitialized storage, one-byte overruns, overflow, rejected writes and unchanged bytes. Check warning counts, messages, level, target and distinct callsites in a thread-local subscriber. Retain the exhaustive native copy test at `memory/copy.rs:311–338`.
- Measure the full unchanged memory view benchmark, including frame reads and writes and both memcpy controls. The primary case is the short 24-byte read versus main. Check 24-byte writes, 256-byte reads and all other lengths separately. Repeat the trial on the combined candidate and compare with alpha 5.
- Use a separate diagnostic sweeping all 64 host offsets, guest residues 0, 3 and 15, and 16 lengths. Verify the data and guard regions and a checksum computed inside the Wasm guest. Keep these results separate from the official suite. Compare process footprint and RSS, inspect the resulting assembly and leave merge approval closed.
