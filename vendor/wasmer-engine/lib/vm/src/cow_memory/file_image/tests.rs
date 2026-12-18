use super::*;
use crate::{CowLinearMemory, LinearMemory};
use std::io::Write;
use wasmer_types::MemoryType;

fn pages(n: u32) -> Pages {
    Pages::try_from_pages(n).expect("pages")
}

/// A private temporary file holding `header` bytes, then `body`.
fn image_file(header: usize, body: &[u8]) -> (tempfile::NamedTempFile, Arc<File>) {
    let mut tmp = tempfile::NamedTempFile::new().expect("temp file");
    tmp.write_all(&vec![0xAA; header]).expect("header");
    tmp.write_all(body).expect("body");
    tmp.flush().expect("flush");
    let file = Arc::new(File::open(tmp.path()).expect("reopen"));
    (tmp, file)
}

fn patterned(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

/// Host pages of `[ptr, ptr + len)` currently resident in this process.
fn resident_pages(ptr: *const u8, len: usize) -> usize {
    let page = region::page::size();
    let mut vec = vec![0u8; len.div_ceil(page)];
    // SAFETY: the range is a live mapping owned by the caller; mincore only
    // writes one byte per page into `vec`, which has exactly that many bytes.
    let rc = unsafe { libc::mincore(ptr as *mut libc::c_void, len, vec.as_mut_ptr().cast()) };
    assert_eq!(rc, 0, "mincore: {}", std::io::Error::last_os_error());
    vec.iter().filter(|&&b| b & 1 != 0).count()
}

#[test]
fn maps_lazily_and_keeps_writes_private() {
    let body = patterned(4 * 65536);
    let header = region::page::size();
    let (tmp, file) = image_file(header, &body);
    let mut buf = CowMemoryBuffer::map_file_private(file, header as u64, pages(4), pages(8))
        .expect("map image");
    assert!(buf.is_file_backed());
    assert_eq!(buf.byte_len(), body.len());
    let ptr = buf.as_slice().as_ptr();
    // The file was just written, so pages may be in the page cache, but the
    // private mapping has not been touched by this test yet.
    let before = resident_pages(ptr, body.len());
    assert_eq!(buf.as_slice()[100], body[100]);
    let after_one = resident_pages(ptr, body.len());
    assert!(
        after_one >= 1,
        "touching a byte must fault at least one page"
    );
    assert!(before <= after_one);
    assert_eq!(buf.as_slice(), &body[..]);

    buf.write_bytes(0, b"private").expect("write");
    assert!(
        !buf.is_file_backed(),
        "a written buffer is no longer the file"
    );
    let on_disk = std::fs::read(tmp.path()).expect("read back");
    assert_eq!(&on_disk[header..header + 7], &body[..7], "file unchanged");
}

#[test]
fn rewind_and_fork_map_the_file_and_reset_the_tail() {
    let body = patterned(2 * 65536);
    let header = region::page::size();
    let (_tmp, file) = image_file(header, &body);
    let snap = CowMemoryBuffer::map_file_private(file, header as u64, pages(2), pages(2))
        .expect("map image");

    let ty = MemoryType::new(pages(1), Some(pages(8)), false).expect("type");
    let mut mem = CowLinearMemory::new(ty, pages(8)).expect("memory");
    mem.grow(pages(3)).expect("grow to 4 pages");
    mem.with_slice_mut(|s| s[3 * 65536] = 9);
    let base = mem.base_ptr();
    mem.rewind_from(&snap).expect("rewind");
    assert_eq!(mem.base_ptr(), base, "rewind keeps the published address");
    assert_eq!(mem.used_pages(), pages(2));
    mem.with_slice(|s| assert_eq!(s, &body[..]));
    mem.with_slice_mut(|s| s[0] = 0xEE);
    assert_eq!(
        snap.as_slice()[0],
        body[0],
        "snapshot isolated from guest writes"
    );
    mem.grow(pages(2)).expect("regrow");
    mem.with_slice(|s| assert_eq!(s[3 * 65536], 0, "tail must be zero after rewind"));

    let fork = snap.fork_cow().expect("fork");
    assert!(fork.is_file_backed());
    assert_eq!(fork.as_slice(), &body[..]);
}

#[test]
fn refuses_short_files_and_unaligned_offsets() {
    let body = patterned(65536);
    let header = region::page::size();
    let (_tmp, file) = image_file(header, &body);
    let short =
        CowMemoryBuffer::map_file_private(Arc::clone(&file), header as u64, pages(2), pages(2));
    assert!(matches!(short, Err(MemoryError::InvalidMemory { .. })));
    let unaligned = CowMemoryBuffer::map_file_private(file, 1, pages(1), pages(1));
    assert!(matches!(unaligned, Err(MemoryError::InvalidMemory { .. })));
}

#[test]
fn zero_on_drop_and_growth_drop_the_file_claim() {
    let body = patterned(65536);
    let header = region::page::size();
    let (_tmp, file) = image_file(header, &body);
    let mut buf =
        CowMemoryBuffer::map_file_private(Arc::clone(&file), header as u64, pages(1), pages(2))
            .expect("map");
    buf.grow_to(pages(2)).expect("grow");
    assert!(!buf.is_file_backed());
    let mut scrubbed =
        CowMemoryBuffer::map_file_private(file, header as u64, pages(1), pages(1)).expect("map");
    scrubbed.set_zero_on_drop(true);
    assert!(!scrubbed.is_file_backed());
    // A copy instead of a file mapping still gives the same bytes.
    assert_eq!(scrubbed.fork_cow().expect("fork").as_slice(), &body[..]);
}

#[test]
fn cache_hint_accepts_a_regular_file() {
    let (_tmp, file) = image_file(0, &patterned(4096));
    drop_file_cache(&file).expect("cache hint");
    prefetch_file_range(&file, 0, 4096).expect("read-ahead hint");
    assert!(
        prefetch_file_range(&file, u64::MAX, 2).is_err(),
        "overflow is refused"
    );
}

#[test]
fn layers_put_delta_pages_over_a_base_and_survive_rewind_and_fork() {
    let page = region::page::size();
    let base_body = patterned(2 * 65536);
    let (_b, base) = image_file(0, &base_body);
    // Delta file: two host pages of 0xD1 and 0xD2.
    let mut delta_body = vec![0xD1u8; page];
    delta_body.extend(vec![0xD2u8; page]);
    let (_d, delta) = image_file(0, &delta_body);
    let extents = [
        FileExtent {
            memory_offset: page as u64,
            file_offset: 0,
            len: page as u64,
        },
        // Above the base: memory between the base and this page must be zero.
        FileExtent {
            memory_offset: 3 * 65536,
            file_offset: page as u64,
            len: page as u64,
        },
    ];
    let buf = CowMemoryBuffer::map_file_layers(
        Arc::clone(&base),
        0,
        base_body.len(),
        Some(Arc::clone(&delta)),
        &extents,
        pages(4),
        pages(6),
    )
    .expect("map layers");
    let mut expect = base_body.clone();
    expect.resize(4 * 65536, 0);
    expect[page..2 * page].fill(0xD1);
    expect[3 * 65536..3 * 65536 + page].fill(0xD2);
    assert!(buf.is_file_backed());
    assert_eq!(buf.as_slice(), &expect[..]);

    let fork = buf.fork_cow().expect("fork");
    assert!(fork.is_file_backed());
    assert_eq!(fork.as_slice(), &expect[..]);

    let ty = MemoryType::new(pages(1), Some(pages(8)), false).expect("type");
    let mut mem = CowLinearMemory::new(ty, pages(8)).expect("memory");
    mem.grow(pages(5)).expect("grow");
    mem.with_slice_mut(|s| s.fill(0x77));
    mem.rewind_from(&buf).expect("rewind");
    mem.with_slice(|s| assert_eq!(s, &expect[..]));

    let bad = [FileExtent {
        memory_offset: 1,
        file_offset: 0,
        len: page as u64,
    }];
    assert!(
        CowMemoryBuffer::map_file_layers(
            base,
            0,
            base_body.len(),
            Some(delta),
            &bad,
            pages(4),
            pages(4)
        )
        .is_err()
    );
}

#[test]
fn working_set_is_recorded_and_prefetched_without_changing_the_mapping() {
    let body = patterned(8 * 65536);
    let header = region::page::size();
    let (_tmp, file) = image_file(header, &body);
    let buf = CowMemoryBuffer::map_file_private(file, header as u64, pages(8), pages(8))
        .expect("map image");
    let total = body.len() as u64;
    assert_eq!(buf.as_slice()[5 * 65536 + 7], body[5 * 65536 + 7]);

    let ranges = buf.cached_ranges().expect("mincore");
    let page = region::page::size() as u64;
    let mut previous_end = 0;
    for &(start, len) in &ranges {
        assert!(len > 0 && start % page == 0 && len % page == 0);
        assert!(
            start >= previous_end && start + len <= total,
            "ordered, inside the buffer"
        );
        assert!(
            start > previous_end || previous_end == 0,
            "neighbours are merged"
        );
        previous_end = start + len;
    }
    let touched = 5 * 65536 + 7;
    assert!(
        ranges.iter().any(|&(s, l)| s <= touched && touched < s + l),
        "the touched page is reported"
    );

    buf.prefetch_ranges(&ranges).expect("recorded ranges");
    // Unaligned, empty, overlapping the end, fully outside and overflowing
    // ranges are clipped or skipped, never an error or an out-of-range call.
    buf.prefetch_ranges(&[
        (3, 10),
        (65536, 0),
        (total - 5, 1 << 40),
        (total, 4096),
        (total + (1 << 30), 4096),
        (u64::MAX - 2, u64::MAX),
    ])
    .expect("odd ranges");
    assert!(buf.is_file_backed(), "a hint leaves the buffer unmodified");
    assert_eq!(buf.as_slice(), &body[..]);

    let empty = CowMemoryBuffer::allocate(pages(4), pages(0)).expect("empty");
    assert!(empty.cached_ranges().expect("empty").is_empty());
    empty.prefetch_ranges(&[(0, 4096)]).expect("empty hint");
}
