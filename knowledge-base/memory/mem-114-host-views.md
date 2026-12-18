# ENG-19 · Map host arrays into guest memory without copying

On macOS arm64, `CowLinearMemory::map_host_view` remaps a host buffer's full 16 KiB pages into a guest's linear memory with `mach_vm_remap`. Read-only views are copy-on-write and freeze at grant time. Shared views must be page aligned and block snapshot, copy and rewind until released. Other platforms get a typed `Unsupported` error.

[Measured results](../../records/ENG-19/02-experiment-and-benchmark.json). Taken under load averages of 73 to 107 on a shared machine, so treat absolute numbers as contended.

## Measured facts

- Page-aligned arrays copy 0 bytes. An array that is not page aligned copies only its partial first and last pages. The landing offset keeps the host address modulo 16 KiB, so 64-byte Arrow alignment survives.
- Time until the guest can read the data, p50: 0.33 ms at 64 MiB and 8.6 ms at 1 GiB. The closest sandboxed competitors were wasmtime and V8 memcpy into warm pages (1.1 ms at 64 MiB) and Arrow IPC over shared memory (1.3 ms at 64 MiB).
- Transfer plus a first full guest pass loses to a warm-destination memcpy. At 64 MiB the map path takes 5.4 ms and the memcpy path 2.2 ms. Every first touch of a mapped 16 KiB page takes a soft fault of about 1.2 µs. Prefault tricks (mlock, `MADV_WILLNEED`) did not beat a warm memcpy.
- Darwin `ri_phys_footprint` and RSS count a shared page once per mapping. After a full guest read, both rise by the full array size even though no new physical page exists. Use the system-wide `host_statistics64` internal page count to see sharing. For 16 worlds of 256 MiB it rose by about 81 MB, compared with 6.46 GB for copies.
- `MemoryStyle::Dynamic { offset_guard_size: 0 }` keeps a bounds check on every guest load. That costs about 20% of SIMD sum throughput compared with the default static style.

## Second pass: prefault and policy

- On Darwin arm64, `VM_FLAGS_SUPERPAGE_SIZE_*` returns `KERN_INVALID_ARGUMENT` for both allocate and remap. `mach_vm_wire` needs the host privileged port, which an ordinary process cannot get. No remap flag pre-fills page tables.
- `mlock` and `MADV_WILLNEED` lose to a warm memcpy at 64 MiB. Touching one byte per page from host threads stops scaling at about 4 to 6 threads, because of the kernel's VM object lock.
- Only one approach beats a warm memcpy at 64 MiB: host threads that start touching pages right after the remap, while the guest is already reading. `map_host_view_with` with `HostViewOptions::default()` does this with six threads and copies arrays under 24 MiB. Both constants come from the probes in `records/ENG-19/raw/prefault-probes/`.
- At 1 GiB the result changed between runs. The prefaulted map was 40.5 and 62.8 ms in two loops of the same run, against 41.5 ms for wasmtime's memcpy into warm pages.
- Views do not slow guest code. The same guest sum ran at the same speed over a mapped view and over ordinary copied guest pages. Views also work with the static memory style.
- Prefault threads must be joined before anything unmaps or protects guest pages. Rewind can protect pages past the snapshot length. `settle_host_view_prefault` runs on map, release, rewind and drop.

## Traps

- The SEC-23 zero-on-drop scrub would zero host pages under a live shared view. `impl Drop for CowMemoryState` detaches shared views first.
- Releasing a read-only view does not remap its range, because a rewind may already have given that range to other guest data.
- Strict write protection of read-only views would crash the host when a WASIX host function writes into the range. A guest write therefore lands in a private copy instead.
