use super::*;
use crate::{CowMemoryBuffer, LinearMemory};
use wasmer_types::{MemoryType, Pages};

/// Page-aligned anonymous host buffer, like a host allocator's large-array path.
struct HostBuf {
    ptr: *mut u8,
    len: usize,
}

impl HostBuf {
    fn new(len: usize) -> Self {
        // SAFETY: anonymous private mapping; checked for MAP_FAILED below.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANON,
                -1,
                0,
            )
        };
        assert_ne!(ptr, libc::MAP_FAILED);
        let mut buf = Self {
            ptr: ptr.cast(),
            len,
        };
        for (i, b) in buf.bytes_mut().iter_mut().enumerate() {
            *b = (i.wrapping_mul(31) ^ (i >> 13)) as u8;
        }
        buf
    }
    fn bytes(&self) -> &[u8] {
        // SAFETY: the mapping lives as long as `self`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
    fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: the mapping lives as long as `self`, and `&mut self` makes this the only borrow.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}

impl Drop for HostBuf {
    fn drop(&mut self) {
        // SAFETY: unmaps exactly the mapping created in `new`.
        unsafe { libc::munmap(self.ptr.cast(), self.len) };
    }
}

fn page() -> usize {
    region::page::size()
}

fn memory(wasm_pages: u32) -> CowLinearMemory {
    let p = Pages::try_from_pages(wasm_pages).expect("pages");
    CowLinearMemory::new(MemoryType::new(p, Some(p), false).expect("type"), p).expect("memory")
}

fn guest(mem: &CowLinearMemory, grant: &HostViewGrant) -> Vec<u8> {
    mem.with_slice(|s| s[grant.guest_offset()..grant.guest_offset() + grant.len()].to_vec())
}

#[test]
fn read_only_view_maps_aligned_pages_without_copying() {
    let host = HostBuf::new(8 * page());
    let mem = memory(4);
    // SAFETY: `host` is live and readable for the call.
    let grant =
        unsafe { mem.map_host_view(page(), host.ptr, host.len, HostViewAccess::ReadOnlySnapshot) }
            .expect("map");
    assert_eq!(grant.mapped_bytes(), host.len);
    assert_eq!(grant.copied_bytes(), 0);
    assert_eq!(guest(&mem, &grant), host.bytes());
    assert_eq!(mem.live_shared_host_views(), 0);
    mem.release_host_view(grant).expect("release");
}

#[test]
fn read_only_view_never_writes_the_host_and_freezes_at_grant() {
    let mut host = HostBuf::new(4 * page());
    let original = host.bytes().to_vec();
    let mem = memory(2);
    // SAFETY: `host` is live.
    let grant =
        unsafe { mem.map_host_view(0, host.ptr, host.len, HostViewAccess::ReadOnlySnapshot) }
            .expect("map");
    mem.with_slice_mut(|s| s[..host.len].fill(0xAB));
    assert_eq!(host.bytes(), &original[..], "guest write reached the host");
    mem.release_host_view(grant).expect("release");

    // A host write after the grant does not change what the guest sees.
    let mem = memory(2);
    // SAFETY: `host` is live.
    let grant =
        unsafe { mem.map_host_view(0, host.ptr, host.len, HostViewAccess::ReadOnlySnapshot) }
            .expect("map");
    host.bytes_mut()[..page()].fill(0x11);
    assert_eq!(guest(&mem, &grant), original);
    mem.release_host_view(grant).expect("release");
}

#[test]
fn unaligned_host_range_copies_only_partial_pages_and_keeps_arrow_alignment() {
    let host = HostBuf::new(10 * page());
    let start = 64 * 3; // 64-byte aligned, not page aligned
    let len = 7 * page() + 1000;
    let mem = memory(4);
    // SAFETY: `start..start+len` lies inside `host`.
    let src = unsafe { host.ptr.add(start) };
    let landing = host_view_landing_offset(1000, src).expect("landing");
    assert_eq!(landing % 64, 0);
    let grant = unsafe { mem.map_host_view(landing, src, len, HostViewAccess::ReadOnlySnapshot) }
        .expect("map");
    assert!(grant.copied_bytes() < 2 * page());
    assert_eq!(grant.copied_bytes() + grant.mapped_bytes(), len);
    assert_eq!(
        grant.copied_bytes(),
        (page() - start) + (start + len) % page()
    );
    assert_eq!(guest(&mem, &grant), &host.bytes()[start..start + len]);
    // Bytes outside the granted range are untouched guest zeros, never neighbouring host bytes.
    mem.with_slice(|s| {
        assert!(s[..landing].iter().all(|b| *b == 0));
        assert!(s[landing + len..].iter().all(|b| *b == 0));
    });
    mem.release_host_view(grant).expect("release");
}

#[test]
fn small_buffer_without_a_full_page_is_copied_at_any_offset() {
    let host = HostBuf::new(page());
    let mem = memory(1);
    let src = unsafe { host.ptr.add(5) };
    let grant =
        unsafe { mem.map_host_view(3, src, 100, HostViewAccess::ReadOnlySnapshot) }.expect("map");
    assert_eq!((grant.mapped_bytes(), grant.copied_bytes()), (0, 100));
    assert_eq!(guest(&mem, &grant), &host.bytes()[5..105]);
    mem.release_host_view(grant).expect("release");
}

#[test]
fn shared_view_round_trips_writes_and_blocks_snapshots_until_released() {
    let mut host = HostBuf::new(4 * page());
    let mem = memory(2);
    let grant =
        unsafe { mem.map_host_view(page(), host.ptr, host.len, HostViewAccess::SharedReadWrite) }
            .expect("map");
    assert_eq!(mem.live_shared_host_views(), 1);
    // Guest result is visible to the host without a copy, and the other way around.
    mem.with_slice_mut(|s| s[page()..page() + 8].copy_from_slice(b"guest-ok"));
    assert_eq!(&host.bytes()[..8], b"guest-ok");
    host.bytes_mut()[100] = 0x42;
    assert_eq!(mem.with_slice(|s| s[page() + 100]), 0x42);

    let refused = |e: MemoryError| matches!(e, MemoryError::UnsupportedOperation { .. });
    assert!(refused(
        mem.snapshot_cow().expect_err("snapshot must be refused")
    ));
    assert!(refused(mem.copy().expect_err("copy must be refused")));
    let other = CowMemoryBuffer::allocate(
        Pages::try_from_pages(2).expect("p"),
        Pages::try_from_pages(2).expect("p"),
    )
    .expect("other");
    let snap = other.fork_cow().expect("snap");
    assert!(refused(
        mem.rewind_from(&snap).expect_err("rewind must be refused")
    ));
    assert!(refused(
        mem.rewind_dirty_from(&snap)
            .expect_err("dirty rewind must be refused")
    ));

    let kept = host.bytes().to_vec();
    mem.release_host_view(grant.clone()).expect("release");
    // After release the guest sees zeros, the host keeps its bytes, and snapshots work again.
    mem.with_slice(|s| assert!(s[page()..page() + host.len].iter().all(|b| *b == 0)));
    assert_eq!(host.bytes(), &kept[..]);
    mem.with_slice_mut(|s| s[page()] = 9);
    assert_eq!(
        host.bytes()[0],
        kept[0],
        "released view still reaches the host"
    );
    mem.snapshot_cow().expect("snapshot after release");
    assert!(matches!(
        mem.release_host_view(grant),
        Err(HostViewError::UnknownGrant(_))
    ));
}

#[test]
fn read_only_view_survives_snapshot_fork_and_rewind() {
    let mut host = HostBuf::new(2 * page());
    let expect = host.bytes().to_vec();
    let mem = memory(1);
    let before = mem.snapshot_cow().expect("before");
    let grant =
        unsafe { mem.map_host_view(0, host.ptr, host.len, HostViewAccess::ReadOnlySnapshot) }
            .expect("map");
    let during = mem.snapshot_cow().expect("snapshot with a read-only view");
    let child = mem.copy().expect("fork with a read-only view");
    host.bytes_mut().fill(0x77);
    mem.with_slice_mut(|s| s[0] ^= 0xFF);
    // SAFETY: `child` is a live CowLinearMemory clone; read its committed bytes.
    let child_bytes =
        unsafe { std::slice::from_raw_parts(child.vmmemory().as_ref().base, host.len) }.to_vec();
    assert_eq!(child_bytes, expect, "fork lost the view contents");
    mem.rewind_from(&during)
        .expect("rewind to the snapshot taken with the view");
    assert_eq!(guest(&mem, &grant), expect);
    mem.rewind_from(&before)
        .expect("rewind to before the grant");
    mem.with_slice(|s| assert!(s[..host.len].iter().all(|b| *b == 0)));
    mem.release_host_view(grant)
        .expect("release is bookkeeping only");
}

#[test]
fn dropping_memory_with_a_live_shared_view_never_scrubs_host_data() {
    let host = HostBuf::new(2 * page());
    let expect = host.bytes().to_vec();
    let mem = memory(1);
    mem.set_zero_on_drop(true);
    let _grant =
        unsafe { mem.map_host_view(0, host.ptr, host.len, HostViewAccess::SharedReadWrite) }
            .expect("map");
    drop(mem);
    assert_eq!(
        host.bytes(),
        &expect[..],
        "SEC-23 scrub zeroed host-owned pages"
    );
}

#[test]
fn guest_keeps_valid_pages_after_the_host_frees_its_buffer() {
    let mem = memory(1);
    let (grant, expect) = {
        let host = HostBuf::new(2 * page());
        let g =
            unsafe { mem.map_host_view(0, host.ptr, host.len, HostViewAccess::ReadOnlySnapshot) }
                .expect("map");
        (g, host.bytes().to_vec())
    };
    assert_eq!(guest(&mem, &grant), expect);
    mem.release_host_view(grant).expect("release");
}

#[test]
fn invalid_requests_return_typed_errors() {
    let host = HostBuf::new(4 * page());
    let mem = memory(1);
    let len = mem.byte_len();
    let ro = HostViewAccess::ReadOnlySnapshot;
    let map = |off: usize, ptr: *const u8, n: usize, a: HostViewAccess| unsafe {
        mem.map_host_view(off, ptr, n, a)
    };
    assert_eq!(map(0, host.ptr, 0, ro), Err(HostViewError::Empty));
    assert!(matches!(
        map(len - 8, host.ptr, 16, ro),
        Err(HostViewError::OutOfBounds { .. })
    ));
    assert!(matches!(
        map(usize::MAX - 2, host.ptr, 16, ro),
        Err(HostViewError::OutOfBounds { .. })
    ));
    assert_eq!(
        map(0, (usize::MAX - 4) as *const u8, 8, ro),
        Err(HostViewError::HostOverflow)
    );
    assert!(matches!(
        map(64, host.ptr, 2 * page(), ro),
        Err(HostViewError::LandingMisaligned { .. })
    ));
    let unaligned = unsafe { host.ptr.add(64) };
    assert!(matches!(
        map(64, unaligned, page(), HostViewAccess::SharedReadWrite),
        Err(HostViewError::SharedNotPageAligned { .. })
    ));
    assert!(matches!(
        map(0, host.ptr, page() + 1, HostViewAccess::SharedReadWrite),
        Err(HostViewError::SharedNotPageAligned { .. })
    ));
    // Nothing was mapped by a refused request.
    mem.with_slice(|s| assert!(s.iter().all(|b| *b == 0)));
    let grant = map(0, host.ptr, 2 * page(), ro).expect("map");
    assert!(matches!(
        map(page(), host.ptr, page(), ro),
        Err(HostViewError::Overlap(_))
    ));
    mem.release_host_view(grant.clone()).expect("release");
    assert!(matches!(
        mem.release_host_view(grant),
        Err(HostViewError::UnknownGrant(_))
    ));
}

fn eager() -> HostViewOptions {
    HostViewOptions {
        prefault_threads: HOST_VIEW_PREFAULT_THREADS,
        copy_below_bytes: 0,
    }
}

#[test]
fn eager_view_matches_lazy_view_byte_for_byte() {
    let host = HostBuf::new(64 * page());
    let mem = memory(32);
    // SAFETY: `host` is live for the call.
    let grant = unsafe {
        mem.map_host_view_with(
            0,
            host.ptr,
            host.len,
            HostViewAccess::ReadOnlySnapshot,
            eager(),
        )
    }
    .expect("map");
    assert_eq!(grant.mapped_bytes(), host.len);
    assert_eq!(grant.copied_bytes(), 0);
    assert_eq!(guest(&mem, &grant), host.bytes());
    mem.release_host_view(grant).expect("release");
}

#[test]
fn rewind_and_drop_wait_for_background_prefault() {
    let host = HostBuf::new(256 * page());
    let pages = |n| Pages::try_from_pages(n).expect("pages");
    let ty = MemoryType::new(pages(1), Some(pages(100)), false).expect("type");
    let mut mem = CowLinearMemory::new(ty, pages(100)).expect("memory");
    let small = mem.snapshot_cow().expect("snapshot");
    mem.grow(pages(80)).expect("grow");
    for _ in 0..8 {
        // SAFETY: `host` is live for the call.
        let grant = unsafe {
            mem.map_host_view_with(
                page(),
                host.ptr,
                host.len,
                HostViewAccess::ReadOnlySnapshot,
                eager(),
            )
        }
        .expect("map");
        // Rewinding to one wasm page protects the mapped range while threads may still touch it.
        mem.rewind_from(&small).expect("rewind");
        assert!(matches!(
            mem.release_host_view(grant),
            Ok(()) | Err(HostViewError::UnknownGrant(_))
        ));
        mem.grow(pages(80)).expect("grow");
    }
    // SAFETY: `host` is live for the call.
    let _grant = unsafe {
        mem.map_host_view_with(
            0,
            host.ptr,
            host.len,
            HostViewAccess::ReadOnlySnapshot,
            eager(),
        )
    }
    .expect("map");
    drop(mem);
}

#[test]
fn small_read_only_range_is_copied_whole_at_any_offset() {
    let host = HostBuf::new(8 * page());
    let mem = memory(4);
    let options = HostViewOptions {
        prefault_threads: 0,
        copy_below_bytes: HOST_VIEW_COPY_BELOW_BYTES,
    };
    // Offset 7 does not match the host's page offset; a mapped view would be refused.
    // SAFETY: `host` is live for the call.
    let grant = unsafe {
        mem.map_host_view_with(
            7,
            host.ptr,
            host.len,
            HostViewAccess::ReadOnlySnapshot,
            options,
        )
    }
    .expect("copy");
    assert_eq!(grant.mapped_bytes(), 0);
    assert_eq!(grant.copied_bytes(), host.len);
    assert_eq!(guest(&mem, &grant), host.bytes());
    mem.release_host_view(grant).expect("release");
    // Shared views never fall back to a copy.
    // SAFETY: `host` is live for the call.
    let shared = unsafe {
        mem.map_host_view_with(
            0,
            host.ptr,
            host.len,
            HostViewAccess::SharedReadWrite,
            options,
        )
    }
    .expect("map");
    assert_eq!(shared.mapped_bytes(), host.len);
    mem.release_host_view(shared).expect("release");
}
