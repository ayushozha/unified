# CI-02 · Grow shared files without replacing live mappings on macOS

Private main 81d8d915 and the previous feature tip have the same pages and
memory filesystem sources. In vendor/wasmer-next/wlk, crates/vfs-mem/src/data.rs
promotes files through provider.shared_pages(0), then reach asks resize to
grow. crates/pages/src/memfd.rs::Memfd::new has already used the sole
ftruncate allowed for this Darwin shared memory descriptor. The next call
fails with EINVAL. host_errno turns it into ENOMEM. Twelve of 29 kernel
mapped tests failed. A separate wlk-pages test failed because Darwin reports
st_blocks as zero even with data. The code in crates/pages/src/map.rs::map_at
checks the logical size before mapping, and Data keeps a high-water mark to
protect existing mappings.

[Apple's shared memory implementation](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/posix_shm.c#L502-L554)
confirmed the one-time allocation. On this Mac a standalone zero/4096 pair
returned error 22. Creating 96 unlinked sparse 4 GiB objects changed the probe's
physical footprint by 16 KiB. Data at both sides of 2 GiB and in the final host
page survived remapping. This is a process measurement, not kernel metadata cost.
A [mincore](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/kern_mman.c#L1539-L1562)
probe found four written pages and then five even after unmapping.

Keep one unlinked descriptor and reserve an addressable wasm32 range, at least
the requested initial size. Keep the logical length under a lock. Refuse
growth past the reservation, protect writes, skip holes on truncation and
include paged-out data when clearing. Count resident pages in bounded batches.
No disk-backed spill of guest bytes, descriptor replacement or remapping of
live aliases. Linux and Android retain memfd_create. Check zero and repeated
growth, shrink, offset overflow, sparse holes, aliases and quota errors.
Measure the old fixed-size path against repeated growth with identical bytes,
including Darwin footprint and RSS. This repairs a host implementation and
does not claim a separate launch feature.

Follow-up from the first green 29-case kernel run. The host page count in
Data::blocks must remain separate from guest allocation accounting. Apple
Silicon uses 16 KiB pages here, so a one-block write could otherwise appear
to consume four guest blocks. Run the existing shared-file quota and mapping
tests on Darwin and keep guest block reporting tied to Data::alloc on that
platform. The Linux-specific seek test needs native SEEK_DATA/SEEK_HOLE and
an 8 GiB offset. Keep its original Linux and Android coverage. Check failures
that can occur after a write reserves quota separately.
