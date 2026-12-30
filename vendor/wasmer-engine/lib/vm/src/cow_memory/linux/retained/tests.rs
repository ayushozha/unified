use super::*;
use crate::{CowLinearMemory, LinearMemory};
use wasmer_types::{MemoryStyle, MemoryType, Pages, WASM_PAGE_SIZE};

fn pages(n: u32) -> Pages {
    Pages::try_from_pages(n).expect("small test heap")
}

fn image() -> CowMemoryBuffer {
    let mut start = CowMemoryBuffer::allocate(pages(3), pages(3)).expect("heap");
    start.write_bytes(0, b"secret").expect("header");
    start
        .write_bytes(start.byte_len() - 1, b"z")
        .expect("trailer");
    start.fork_cow().expect("sealed file")
}

fn memory(s: &CowMemoryBuffer, blank: bool) -> CowLinearMemory {
    let ty = MemoryType::new(s.used_pages(), Some(pages(5)), false).expect("type");
    let style = MemoryStyle::Dynamic {
        offset_guard_size: 65536,
    };
    if blank {
        CowLinearMemory::new_zeroed_for_snapshot(s, ty, pages(5), style)
    } else {
        CowLinearMemory::from_snapshot(s, ty, pages(5), style)
    }
    .expect("worker")
}

fn modified(s: &CowMemoryBuffer) -> Arc<CowMemoryBuffer> {
    let m = memory(s, false);
    m.with_slice_mut(|data| {
        data[..6].fill(0);
        data[WASM_PAGE_SIZE + 7] = 81;
    });
    m.snapshot_cow().expect("retained")
}

#[test]
fn live_siblings_share_the_file_and_restore_zero_changes() {
    let base = image();
    let left = modified(&base);
    let work = memory(&base, false);
    let p = work.base_ptr();
    work.with_slice_mut(|data| {
        data[1] = 97;
        data[WASM_PAGE_SIZE + 13] = 65;
        data[2 * WASM_PAGE_SIZE + 15] = 4;
    });
    let right = work.snapshot_cow().expect("right");
    assert!(left.original_image().is_none());
    for snap in [&left, &right] {
        assert!(base.shares_origin(snap));
        assert!(!snap.known_view().expect("unexposed").changes.is_empty());
    }
    for _ in 0..64 {
        work.rewind_from(&left).expect("left");
        assert_eq!(work.base_ptr(), p);
        work.with_slice(|v| {
            assert_eq!(v, left.as_slice());
            assert_eq!(&v[..6], &[0; 6]);
            assert_eq!(v[WASM_PAGE_SIZE + 7], 81);
            assert_eq!(v[WASM_PAGE_SIZE + 13], 0);
        });
        assert_eq!(work.rewind_dirty_from(&right).expect("right"), None);
        work.with_slice(|v| assert_eq!(v, right.as_slice()));
    }
    assert_eq!(&base.as_slice()[..6], b"secret");
    assert_eq!(base.as_slice()[WASM_PAGE_SIZE + 7], 0);
}

#[test]
fn descendants_survive_dropped_parents_and_blank_startup() {
    let next = {
        let base = image();
        let saved = modified(&base);
        let live = memory(&saved, false);
        live.with_slice(|v| assert_eq!(v, saved.as_slice()));
        live.with_slice_mut(|v| v[2 * WASM_PAGE_SIZE] = 55);
        let next = live.snapshot_cow().expect("descendant");
        assert!(base.shares_origin(&next));
        next
    };
    let blank = memory(&next, true);
    blank.with_slice(|v| assert!(v.iter().all(|&x| x == 0)));
    blank.with_slice_mut(|v| v[9] = 77);
    blank.rewind_from(&next).expect("activate");
    blank.with_slice(|v| {
        assert_eq!(v, next.as_slice());
        assert_eq!(v[9], 0);
        assert_eq!(v[WASM_PAGE_SIZE + 7], 81);
        assert_eq!(v[2 * WASM_PAGE_SIZE], 55);
        assert_eq!(v[v.len() - 1], b'z');
    });
}

#[test]
fn escaped_pointer_and_replaced_overlay_never_reuse_stale_ranges() {
    let base = image();
    let mut saved = Arc::try_unwrap(modified(&base)).unwrap_or_else(|_| panic!("unique snapshot"));
    assert!(saved.known_view().is_some());
    saved.overwrite_cow_from(&base).expect("clear overlay");
    assert_eq!(saved.as_slice(), base.as_slice());
    assert!(saved.known_view().is_none());
    let p = saved.base_ptr();
    saved.overwrite_cow_from(&modified(&base)).expect("restore");
    // SAFETY: the previously returned mapping is pinned and exclusively held.
    unsafe { p.add(2 * WASM_PAGE_SIZE).write_volatile(42) };
    assert!(saved.known_view().is_none());
    let other = memory(&base, false);
    other.rewind_from(&saved).expect("copy all bytes");
    other.with_slice(|v| {
        assert_eq!(v, saved.as_slice());
        assert_eq!(v[2 * WASM_PAGE_SIZE], 42);
    });
}

#[test]
fn resized_and_scrubbed_heaps_copy_only_the_valid_prefix() {
    let base = image();
    let saved = modified(&base);
    for n in [1, 3, 4] {
        let other = saved.fork_cow_resized(pages(n), pages(5)).expect("size");
        let len = other.byte_len().min(saved.byte_len());
        assert_eq!(&other.as_slice()[..len], &saved.as_slice()[..len]);
        assert!(other.as_slice()[len..].iter().all(|&x| x == 0));
    }
    let mut live = memory(&saved, false);
    live.grow(pages(1)).expect("grow");
    live.with_slice_mut(|v| v[3 * WASM_PAGE_SIZE] = 66);
    let grown = live.snapshot_cow().expect("larger image");
    assert_eq!(grown.as_slice()[3 * WASM_PAGE_SIZE], 66);
    assert!(!base.shares_origin(&grown));
    live.set_zero_on_drop(true);
    let private = live.snapshot_cow().expect("private");
    assert!(private.zero_on_drop());
    assert!(private.view.is_none());
    assert_eq!(private.as_slice(), grown.as_slice());
}

#[test]
fn fragmented_or_unrelated_state_uses_an_independent_image() {
    let page = region::page::size();
    let len = (2 * dirty::MAX_SNAPSHOT_RUNS + 1) * page;
    let size = pages(len.div_ceil(WASM_PAGE_SIZE) as u32);
    let base = CowMemoryBuffer::allocate(size, size)
        .expect("heap")
        .fork_cow()
        .expect("original");
    let mut active = base.fork_cow().expect("child");
    for offset in (0..len - 2 * page).step_by(2 * page) {
        active.write_bytes(offset, &[37]).expect("modify");
    }
    let limit = active.retain_private().expect("bounded private ranges");
    assert_eq!(
        limit.known_view().expect("view").changes.len(),
        dirty::MAX_SNAPSHOT_RUNS
    );
    assert_eq!(limit.as_slice(), active.as_slice());
    assert!(base.shares_origin(&limit));
    active
        .write_bytes(len - page, &[61])
        .expect("one extra range");
    assert!(active.retain_private().is_none());
    assert_eq!(limit.as_slice()[len - page], 0);
    let saved = active.fork_cow().expect("fallback");
    assert!(!base.shares_origin(&saved));
    assert_eq!(saved.as_slice(), active.as_slice());
    let unrelated = image();
    let shifted = modified(&image());
    assert!(!unrelated.shares_origin(&shifted));
    let dst = memory(&unrelated, false);
    dst.rewind_from(&shifted).expect("full copy");
    dst.with_slice(|v| assert_eq!(v, shifted.as_slice()));
}
