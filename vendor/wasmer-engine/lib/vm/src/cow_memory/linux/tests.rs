use super::*;
use crate::{CowLinearMemory, LinearMemory};
use wasmer_types::{MemoryStyle, MemoryType};

fn pages(n: u32) -> Pages {
    Pages::try_from_pages(n).expect("small test size")
}

fn image() -> CowMemoryBuffer {
    let mut live = CowMemoryBuffer::allocate(pages(4), pages(3)).expect("allocate");
    live.write_bytes(0, b"abc").expect("header");
    live.write_bytes(live.byte_len() - 1, b"z")
        .expect("trailer");
    live.fork_cow().expect("snapshot")
}

#[test]
fn seals_and_lifetime_are_shared_without_sharing_private_writes() {
    let original = image();
    let image_file = original.original_image().expect("memfd available");
    let weak = Arc::downgrade(image_file);
    assert!(image_file.file.write_at(b"x", 0).is_err());
    assert!(image_file.file.set_len(0).is_err());
    assert!(
        image_file
            .file
            .set_len(2 * original.byte_len() as u64)
            .is_err()
    );
    let mut left = original.fork_cow().expect("left");
    let right = original.fork_cow().expect("right");
    assert!(Arc::ptr_eq(
        image_file,
        left.original_image().expect("shared file")
    ));
    assert!(Arc::ptr_eq(
        image_file,
        right.original_image().expect("shared file")
    ));
    left.write_bytes(0, b"xyz").expect("private header");
    left.zero_range(left.byte_len() - 1, 1)
        .expect("private trailer");
    assert_eq!(right.as_slice(), original.as_slice());
    assert_ne!(left.as_slice(), right.as_slice());
    let child = left.fork_cow().expect("nested fork");
    assert_eq!(child.as_slice(), left.as_slice());
    assert!(!Arc::ptr_eq(
        image_file,
        child.original_image().expect("changed root")
    ));
    drop(original);
    drop(right);
    assert!(weak.upgrade().is_some());
    drop(left);
    assert!(weak.upgrade().is_none());
}

#[test]
fn escaped_mutable_pointer_never_becomes_a_clean_source_again() {
    let original = image();
    let mut copy = original.fork_cow().expect("new view");
    let p = copy.base_ptr();
    assert!(copy.original_image().is_none());
    copy.overwrite_cow_from(&original).expect("rewind");
    assert!(copy.original_image().is_none());
    // SAFETY: the original writable mapping is pinned across the rewind.
    unsafe { p.write_volatile(9) };
    let fork = copy.fork_cow().expect("fork after raw update");
    assert_eq!(fork.as_slice()[0], 9);
    assert_eq!(original.as_slice()[0], b'a');
    let mut dst = original.fork_cow().expect("second view");
    dst.overwrite_cow_from(&copy).expect("copy modified source");
    assert_eq!(dst.as_slice()[0], 9);
    assert!(dst.view.is_none());
}

#[test]
fn reset_discards_changes_without_moving_a_bound_mapping() {
    let snap = image();
    let ty = MemoryType::new(pages(1), Some(pages(5)), false).expect("type");
    let style = MemoryStyle::Dynamic {
        offset_guard_size: 65536,
    };
    let mut memory = CowLinearMemory::from_snapshot(&snap, ty, pages(5), style).expect("live view");
    let base = memory.base_ptr();
    for n in 0..1024 {
        let pos = (n * 1021) % snap.byte_len();
        memory.with_slice_mut(|bytes| bytes[pos] ^= 0xff);
        memory.rewind_from(&snap).expect("reset");
        assert_eq!(memory.base_ptr(), base);
        memory.with_slice(|bytes| assert_eq!(bytes[pos], snap.as_slice()[pos]));
    }
    let state = memory.inner.state.lock().expect("state");
    assert!(state.buf.view.is_some());
    assert_eq!(state.buf.offset_guard_size(), 65536);
    drop(state);
    memory.grow(pages(1)).expect("grow past image");
    memory.with_slice_mut(|bytes| bytes[snap.byte_len()] = 0xfe);
    memory.rewind_from(&snap).expect("shrink");
    memory.grow(pages(1)).expect("regrow");
    memory.with_slice(|bytes| {
        assert_eq!(&bytes[..snap.byte_len()], snap.as_slice());
        assert!(bytes[snap.byte_len()..].iter().all(|&b| b == 0));
    });
    assert_eq!(memory.base_ptr(), base);
}

#[test]
fn unrelated_parent_and_resized_children_never_reuse_stale_pages() {
    let a = image();
    let mut b = image();
    b.write_bytes(0, b"def").expect("other header");
    let b = b.fork_cow().expect("other snapshot");
    let mut copy = a.fork_cow().expect("view");
    copy.overwrite_cow_from(&b).expect("different file");
    assert_eq!(&copy.as_slice()[..3], b"def");
    assert!(copy.view.is_none());
    for size in [1, 3, 5] {
        let resized = b.fork_cow_resized(pages(size), pages(6)).expect("resize");
        let n = resized.byte_len().min(b.byte_len());
        assert_eq!(&resized.as_slice()[..n], &b.as_slice()[..n]);
        assert!(resized.as_slice()[n..].iter().all(|&v| v == 0));
        assert_eq!(resized.original_image().is_some(), size <= 3);
    }
}

#[test]
fn private_scrubbing_and_empty_buffers_do_not_freeze() {
    let live = CowMemoryBuffer::allocate(pages(3), pages(1))
        .expect("allocate")
        .with_zero_on_drop(true);
    let copy = live.fork_cow().expect("private copy");
    assert!(copy.view.is_none() && copy.zero_on_drop());
    let empty = CowMemoryBuffer::allocate(pages(1), Pages::ZERO).expect("empty");
    assert!(empty.fork_cow().expect("empty fork").view.is_none());
    let snapshot = image();
    let ty = MemoryType::new(pages(1), Some(pages(2)), false).expect("type");
    assert!(
        CowLinearMemory::from_snapshot(
            &snapshot,
            ty,
            pages(4),
            MemoryStyle::Dynamic {
                offset_guard_size: 0
            }
        )
        .is_err()
    );
}

#[test]
fn concurrent_siblings_keep_distinct_writes() {
    let snap = image();
    std::thread::scope(|scope| {
        for id in 1..=4 {
            let root = &snap;
            scope.spawn(move || {
                let mut child = root.fork_cow().expect("sibling");
                for _ in 0..32 {
                    child.write_bytes(0, &[id]).expect("set");
                    assert_eq!(child.as_slice()[0], id);
                    child.overwrite_cow_from(root).expect("restore");
                    assert_eq!(child.as_slice()[0], b'a');
                }
            });
        }
    });
    assert_eq!(&snap.as_slice()[..3], b"abc");
}

#[test]
fn no_file_descriptors_left_uses_an_independent_memory_copy() {
    const CHILD: &str = "WASMER_COW_FD_LIMIT_CHILD";
    if std::env::var_os(CHILD).is_none() {
        // Isolate the descriptor limit from other tests in this process.
        let status = std::process::Command::new(std::env::current_exe().expect("test executable"))
            .env(CHILD, "1")
            .args([
                "--test-threads=1",
                "no_file_descriptors_left_uses_an_independent_memory_copy",
            ])
            .status()
            .expect("test child");
        assert!(status.success());
        return;
    }
    let mut live = CowMemoryBuffer::allocate(pages(1), pages(1)).expect("allocate");
    live.write_bytes(0, b"abc").expect("header");
    let mut limits = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: pointer to a valid writable limit struct in the test-only child.
    assert_eq!(
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) },
        0
    );
    let blocked = libc::rlimit {
        rlim_cur: 0,
        rlim_max: limits.rlim_max,
    };
    // SAFETY: lower only this child's soft limit, then restore it.
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &blocked) }, 0);
    let result = live.fork_cow();
    // SAFETY: the hard limit is unchanged and limits holds the previous values.
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limits) }, 0);
    let copy = result.expect("ordinary fallback");
    live.zero_range(0, 3).expect("clear");
    assert!(copy.view.is_none());
    assert_eq!(&copy.as_slice()[..3], b"abc");
}

#[test]
fn startup_never_observes_sparse_or_truncated_image_contents() {
    let page = region::page::size();
    let size = (2 * MAX_INITIAL_RUNS + 12) * page;
    let n = pages(size.div_ceil(wasmer_types::WASM_PAGE_SIZE) as u32);
    let mut live = CowMemoryBuffer::allocate(n, n).expect("heap");
    for offset in (0..size).step_by(2 * page) {
        live.write_bytes(offset, b"parent").expect("write");
    }
    live.write_bytes(live.byte_len() - 1, &[1]).expect("last");
    let root = live.fork_cow().expect("freeze");
    let image = root.original_image().expect("image");
    assert_eq!(image.initialized.len(), MAX_INITIAL_RUNS);
    for count in [n, pages(1), pages(n.pages() - 1)] {
        let snapshot = root.fork_cow_resized(count, n).expect("resize");
        let ty = MemoryType::new(count, Some(n), false).expect("type");
        let memory = CowLinearMemory::new_zeroed_for_snapshot(
            &snapshot,
            ty,
            n,
            MemoryStyle::Dynamic {
                offset_guard_size: 65536,
            },
        )
        .expect("fresh heap");
        let base = memory.base_ptr();
        memory.with_slice(|bytes| assert!(bytes.iter().all(|&b| b == 0)));
        memory.with_slice_mut(|bytes| bytes[page + 1] = 88);
        memory.rewind_from(&snapshot).expect("restore");
        memory.with_slice(|bytes| assert_eq!(bytes, snapshot.as_slice()));
        assert_eq!(memory.base_ptr(), base);
        assert!(
            memory
                .inner
                .state
                .lock()
                .expect("state")
                .buf
                .shares_origin(&snapshot)
        );
    }
    assert_eq!(root.as_slice(), live.as_slice());
}

#[test]
fn startup_keeps_declared_size_and_respects_private_scrubbing() {
    let mut snapshot = image();
    let style = MemoryStyle::Dynamic {
        offset_guard_size: 0,
    };
    for minimum in [pages(1), pages(4)] {
        let ty = MemoryType::new(minimum, Some(pages(4)), false).expect("type");
        let memory = CowLinearMemory::new_zeroed_for_snapshot(&snapshot, ty, pages(4), style)
            .expect("initial size");
        assert_eq!(memory.used_pages(), minimum);
        memory.with_slice(|bytes| assert!(bytes.iter().all(|&b| b == 0)));
        assert_eq!(memory.rewind_dirty_from(&snapshot).expect("reset"), None);
        memory.with_slice(|bytes| assert_eq!(bytes, snapshot.as_slice()));
    }
    snapshot.set_zero_on_drop(true);
    let ty = MemoryType::new(pages(3), Some(pages(4)), false).expect("type");
    let memory =
        CowLinearMemory::new_zeroed_for_snapshot(&snapshot, ty, pages(4), style).expect("private");
    assert!(memory.zero_on_drop());
    assert_eq!(
        memory.rewind_dirty_from(&snapshot).expect("private copy"),
        None
    );
    memory.with_slice(|bytes| assert_eq!(bytes, snapshot.as_slice()));
}
