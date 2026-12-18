//! Linear memory backed by an immutable file on disk (`AGT-21`).
//!
//! A hibernated world keeps its memory in a regular file. Waking maps that
//! file `MAP_PRIVATE` into a fresh reservation, so pages are read from the page
//! cache or the disk only when the guest first touches them, and guest writes
//! stay private. The file must never change while any mapping of it exists:
//! callers write a new file for each image and replace paths with `rename`.

use super::{CowMemoryBuffer, MemoryError, Pages, RawRegion};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// One immutable range of an image file mapped at `memory_offset`.
struct Layer {
    file: Arc<File>,
    file_offset: u64,
    memory_offset: usize,
    len: usize,
}

/// A page-aligned range of a delta file that replaces part of a base image
/// (see [`CowMemoryBuffer::map_file_layers`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileExtent {
    /// Byte offset in linear memory.
    pub memory_offset: u64,
    /// Byte offset in the delta file.
    pub file_offset: u64,
    /// Length in bytes.
    pub len: u64,
}

pub(super) struct FileView {
    // Applied in order: later layers cover earlier ones.
    layers: Arc<[Layer]>,
    // Bytes of linear memory backed by the first layer; the rest up to
    // `used_pages` is fresh zero memory.
    base_len: usize,
    // True while the mapped bytes still equal the files. Cleared on any write
    // or escaped pointer and never set again.
    original: AtomicBool,
}

impl FileView {
    pub(super) fn expose(&self) {
        self.original.store(false, Ordering::Relaxed);
    }
}

fn map_error(what: &str) -> MemoryError {
    MemoryError::Region(format!("{what}: {}", std::io::Error::last_os_error()))
}

fn os_offset(value: u64) -> Result<libc::off_t, MemoryError> {
    libc::off_t::try_from(value)
        .map_err(|_| MemoryError::Region("file image offset overflow".to_string()))
}

/// Replace `[addr, addr + len)` of a reservation with `prot` pages that are
/// either a private mapping of `file` at `offset` or fresh zero memory.
///
/// # Safety
///
/// `[addr, addr + len)` must lie inside a reservation owned by the caller, and
/// no guest code or borrowed slice may be reading it during the call.
unsafe fn map_fixed(
    addr: usize,
    len: usize,
    prot: libc::c_int,
    file: Option<(&File, libc::off_t)>,
) -> Result<(), MemoryError> {
    if len == 0 {
        return Ok(());
    }
    let (flags, fd, offset) = match file {
        Some((f, off)) => (libc::MAP_PRIVATE | libc::MAP_FIXED, f.as_raw_fd(), off),
        None => (libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_FIXED, -1, 0),
    };
    // SAFETY: the caller guarantees the range is ours and unused, so MAP_FIXED
    // only replaces our own pages. A file mapping keeps the file object alive
    // until it is unmapped; the file length was checked by the caller.
    let mapped = unsafe { libc::mmap(addr as *mut libc::c_void, len, prot, flags, fd, offset) };
    if mapped == libc::MAP_FAILED {
        return Err(map_error("mmap of hibernation image failed"));
    }
    Ok(())
}

/// Lay `layers` over `[0, used)` of `region` and reset `[used, prev_accessible)`
/// to inaccessible zero pages. `[base_len, used)` becomes fresh zero memory
/// before the remaining layers are applied.
fn apply_layers(
    region: &mut RawRegion,
    layers: &[Layer],
    base_len: usize,
    used: usize,
    prev_accessible: usize,
) -> Result<(), MemoryError> {
    if used > region.total_bytes || prev_accessible > region.total_bytes || base_len > used {
        return Err(MemoryError::Region(
            "file image mapping exceeds reservation".to_string(),
        ));
    }
    let rw = libc::PROT_READ | libc::PROT_WRITE;
    for (i, layer) in layers.iter().enumerate() {
        if layer
            .memory_offset
            .checked_add(layer.len)
            .is_none_or(|e| e > used)
        {
            return Err(MemoryError::Region("file layer outside memory".to_string()));
        }
        // SAFETY: the layer lies inside `[0, used)`, which is inside the
        // reservation owned by `region` (checked above). The caller holds
        // `&mut` access to the buffer, so nothing reads these pages meanwhile.
        unsafe {
            map_fixed(
                region.addr + layer.memory_offset,
                layer.len,
                rw,
                Some((&layer.file, os_offset(layer.file_offset)?)),
            )?;
        }
        if i == 0 {
            // SAFETY: same reservation; the part above the base becomes fresh
            // zero memory so it cannot show stale bytes.
            unsafe { map_fixed(region.addr + base_len, used - base_len, rw, None)? };
        }
    }
    if layers.is_empty() {
        // SAFETY: same reservation as above.
        unsafe { map_fixed(region.addr, used, rw, None)? };
    }
    if prev_accessible > used {
        // SAFETY: same reservation; the tail becomes inaccessible zero pages
        // so a later grow cannot see stale bytes.
        unsafe {
            map_fixed(
                region.addr + used,
                prev_accessible - used,
                libc::PROT_NONE,
                None,
            )?
        };
    }
    Ok(())
}

fn check_file_range(file: &File, offset: u64, len: usize) -> Result<(), MemoryError> {
    let page = region::page::size() as u64;
    if !offset.is_multiple_of(page) || !(len as u64).is_multiple_of(page) {
        return Err(MemoryError::InvalidMemory {
            reason: format!("image range {offset}+{len} is not aligned to {page}"),
        });
    }
    let end = offset
        .checked_add(len as u64)
        .ok_or_else(|| MemoryError::Generic("image range overflow".to_string()))?;
    let file_len = file
        .metadata()
        .map_err(|e| MemoryError::Region(format!("image metadata: {e}")))?
        .len();
    if file_len < end {
        return Err(MemoryError::InvalidMemory {
            reason: format!("image file holds {file_len} bytes, needs {end}"),
        });
    }
    Ok(())
}

impl CowMemoryBuffer {
    /// Map `used_pages` of linear memory from `file` starting at `offset`,
    /// without reading it. Pages are faulted in on first access and guest
    /// writes stay private to this mapping.
    ///
    /// `offset` must be aligned to the host page size and `file` must hold at
    /// least `offset + used_pages * 64 KiB` bytes. The file must not be
    /// modified or truncated while the returned buffer or any buffer mapped
    /// from it exists; a shorter file would raise `SIGBUS` on access.
    pub fn map_file_private(
        file: Arc<File>,
        offset: u64,
        used_pages: Pages,
        reservation_pages: Pages,
    ) -> Result<Self, MemoryError> {
        let len = used_pages.bytes().0;
        Self::map_file_layers(file, offset, len, None, &[], used_pages, reservation_pages)
    }

    /// Map a base image and lay page-aligned ranges of a delta file over it.
    ///
    /// `[0, base_len)` comes from `base` at `base_offset`, the rest of
    /// `used_pages` starts as zero, and every extent then replaces its range
    /// with the matching bytes of `delta`. Nothing is read now; pages fault
    /// in on first access and guest writes stay private. Extents must be
    /// aligned to the host page size and lie inside `used_pages`. Neither file
    /// may change while any buffer mapped from them exists.
    pub fn map_file_layers(
        base: Arc<File>,
        base_offset: u64,
        base_len: usize,
        delta: Option<Arc<File>>,
        extents: &[FileExtent],
        used_pages: Pages,
        reservation_pages: Pages,
    ) -> Result<Self, MemoryError> {
        let used = used_pages.bytes().0;
        if base_len > used {
            return Err(MemoryError::InvalidMemory {
                reason: format!("base image of {base_len} bytes exceeds {used} used bytes"),
            });
        }
        check_file_range(&base, base_offset, base_len)?;
        let mut layers = Vec::with_capacity(1 + extents.len());
        layers.push(Layer {
            file: base,
            file_offset: base_offset,
            memory_offset: 0,
            len: base_len,
        });
        if !extents.is_empty() {
            let delta = delta.ok_or_else(|| MemoryError::InvalidMemory {
                reason: "extents without a delta file".to_string(),
            })?;
            for e in extents {
                let len = usize::try_from(e.len)
                    .map_err(|_| MemoryError::Generic("extent length overflow".to_string()))?;
                let at = usize::try_from(e.memory_offset)
                    .map_err(|_| MemoryError::Generic("extent offset overflow".to_string()))?;
                let page = region::page::size();
                if !at.is_multiple_of(page) || at.checked_add(len).is_none_or(|end| end > used) {
                    return Err(MemoryError::InvalidMemory {
                        reason: format!("extent {at}+{len} is misaligned or outside memory"),
                    });
                }
                check_file_range(&delta, e.file_offset, len)?;
                layers.push(Layer {
                    file: Arc::clone(&delta),
                    file_offset: e.file_offset,
                    memory_offset: at,
                    len,
                });
            }
        }
        let mut out = Self::allocate(reservation_pages, used_pages)?;
        apply_layers(&mut out.region, &layers, base_len, used, used)?;
        out.file_view = Some(FileView {
            layers: layers.into(),
            base_len,
            original: AtomicBool::new(true),
        });
        Ok(out)
    }

    /// True while this buffer is an unmodified private mapping of image files.
    pub fn is_file_backed(&self) -> bool {
        self.original_view().is_some()
    }

    fn original_view(&self) -> Option<&FileView> {
        let view = self.file_view.as_ref()?;
        (!self.zero_on_drop && view.original.load(Ordering::Relaxed)).then_some(view)
    }

    /// Another private mapping of the same files. Returns `None` if this buffer
    /// is not an unmodified file mapping.
    pub(super) fn file_fork(&self) -> Option<Result<Self, MemoryError>> {
        let view = self.original_view()?;
        let used = self.byte_len();
        Some((|| {
            let mut out = Self::allocate(self.used_pages, self.used_pages)?;
            apply_layers(&mut out.region, &view.layers, view.base_len, used, used)?;
            out.file_view = Some(FileView {
                layers: Arc::clone(&view.layers),
                base_len: view.base_len,
                original: AtomicBool::new(true),
            });
            Ok(out)
        })())
    }

    /// Rewind this working buffer by mapping `src`'s files instead of copying.
    /// Returns `None` if `src` is not an unmodified file mapping.
    pub(super) fn file_overwrite(&mut self, src: &Self) -> Option<Result<(), MemoryError>> {
        let view = src.original_view()?;
        let len = src.byte_len();
        let prev = self.byte_len();
        let result = apply_layers(&mut self.region, &view.layers, view.base_len, len, prev);
        // The working buffer is writable by the guest, so it never claims to
        // equal the files.
        self.file_view = None;
        if result.is_ok() {
            self.used_pages = src.used_pages;
        }
        Some(result)
    }

    /// Byte ranges `(memory_offset, len)` of this buffer whose pages the OS
    /// currently holds in memory, in order and merged (`mincore`).
    ///
    /// Taken on a file mapping after a first request that began with the
    /// image out of the page cache and without a whole-image prefetch, this is
    /// the set of pages that request read from disk. Feed it to
    /// [`Self::prefetch_ranges`] on later wakes of similar worlds. On a warm
    /// image it returns everything cached, which is correct but not useful.
    pub fn cached_ranges(&self) -> std::io::Result<Vec<(u64, u64)>> {
        let len = self.byte_len();
        let mut out: Vec<(u64, u64)> = Vec::new();
        if len == 0 {
            return Ok(out);
        }
        let page = region::page::size();
        let mut vec = vec![0u8; len.div_ceil(page)];
        // SAFETY: `[addr, addr + len)` is this buffer's committed mapping and
        // stays mapped while `self` is borrowed; `mincore` only writes one
        // byte per host page into `vec`, which holds exactly that many bytes.
        let rc = unsafe {
            libc::mincore(
                self.region.addr as *mut libc::c_void,
                len,
                vec.as_mut_ptr().cast(),
            )
        };
        if rc != 0 {
            return Err(std::io::Error::last_os_error());
        }
        for (i, _) in vec.iter().enumerate().filter(|(_, b)| **b & 1 != 0) {
            let at = (i * page) as u64;
            match out.last_mut() {
                Some((start, run)) if *start + *run == at => *run += page as u64,
                _ => out.push((at, page as u64)),
            }
        }
        Ok(out)
    }

    /// Ask the OS to start reading `ranges` (`(memory_offset, len)` in bytes)
    /// of this mapping now, in the background (`madvise(MADV_WILLNEED)`).
    ///
    /// A wake that knows which pages the first request will read (see
    /// [`Self::cached_ranges`]) calls this right after mapping, so those pages
    /// are read from disk together instead of one page fault at a time. It is
    /// only a hint: nothing is copied, no page becomes private, and ranges
    /// outside the buffer are clipped or skipped.
    pub fn prefetch_ranges(&self, ranges: &[(u64, u64)]) -> std::io::Result<()> {
        let total = self.byte_len() as u64;
        let page = region::page::size() as u64;
        for &(offset, len) in ranges {
            let end = offset.saturating_add(len).min(total);
            let start = offset - offset % page;
            if len == 0 || start >= end {
                continue;
            }
            let end = end.div_ceil(page) * page;
            // SAFETY: `start..end` was clipped to this buffer's committed
            // mapping (whose length is a multiple of the host page size), and
            // `MADV_WILLNEED` never changes page contents or protections.
            let rc = unsafe {
                libc::madvise(
                    (self.region.addr + start as usize) as *mut libc::c_void,
                    (end - start) as usize,
                    libc::MADV_WILLNEED,
                )
            };
            if rc != 0 {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

/// Ask the kernel not to keep `file`'s pages cached (macOS: disable caching
/// for later I/O on this descriptor; Linux: drop clean cached pages). Used so
/// hibernated images do not occupy RAM through the page cache either.
pub fn drop_file_cache(file: &File) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        // SAFETY: valid open descriptor and a documented integer argument.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1) } == -1 {
            return Err(std::io::Error::last_os_error());
        }
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: valid open descriptor; zero length means the whole file.
        let rc = unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
        if rc != 0 {
            return Err(std::io::Error::from_raw_os_error(rc));
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = file;
    Ok(())
}

/// Start reading `[offset, offset + len)` of `file` into the page cache in the
/// background (macOS `F_RDADVISE`, Linux `POSIX_FADV_WILLNEED`). Returns at
/// once; nothing becomes resident in this process until a mapping touches it,
/// and a page already cached costs nothing more.
pub fn prefetch_file_range(file: &File, offset: u64, len: u64) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let end = offset
            .checked_add(len)
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        let mut at = offset;
        while at < end {
            // `ra_count` is a C int, so advise at most 1 GiB per call.
            let count = (end - at).min(1 << 30);
            let arg = libc::radvisory {
                ra_offset: libc::off_t::try_from(at)
                    .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?,
                ra_count: libc::c_int::try_from(count)
                    .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?,
            };
            // SAFETY: valid open descriptor; `arg` is a live, properly aligned
            // `radvisory` that the kernel only reads during the call.
            if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_RDADVISE, &arg) } == -1 {
                return Err(std::io::Error::last_os_error());
            }
            at += count;
        }
    }
    #[cfg(target_os = "linux")]
    {
        let off = libc::off_t::try_from(offset)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        let n = libc::off_t::try_from(len)
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        // SAFETY: valid open descriptor and plain integer arguments.
        let rc =
            unsafe { libc::posix_fadvise(file.as_raw_fd(), off, n, libc::POSIX_FADV_WILLNEED) };
        if rc != 0 {
            return Err(std::io::Error::from_raw_os_error(rc));
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = (file, offset, len);
    Ok(())
}

/// Host page size: the granularity of [`FileExtent`]s.
pub fn host_page_size() -> usize {
    region::page::size()
}

/// Make sure `[offset, offset + len)` of a file that was extended with
/// `set_len` occupies no disk blocks. Linux file systems already leave such
/// ranges as holes; APFS zero-fills gaps below 16 MiB, so macOS punches them.
pub fn ensure_hole(file: &File, offset: u64, len: u64) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let arg = libc::fpunchhole_t {
            fp_flags: 0,
            reserved: 0,
            fp_offset: libc::off_t::try_from(offset)
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?,
            fp_length: libc::off_t::try_from(len)
                .map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?,
        };
        // SAFETY: valid descriptor and a pointer to a live, initialized
        // `fpunchhole_t` for the duration of the call.
        if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PUNCHHOLE, &arg) } == -1 {
            return Err(std::io::Error::last_os_error());
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (file, offset, len);
    Ok(())
}

#[cfg(test)]
mod tests;
