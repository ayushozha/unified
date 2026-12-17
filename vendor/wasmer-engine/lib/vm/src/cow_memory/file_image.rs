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

/// One immutable memory region inside an image file.
struct Image {
    file: Arc<File>,
    offset: u64,
}

pub(super) struct FileView {
    image: Arc<Image>,
    // True while the mapped bytes still equal the file. Cleared on any write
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

/// Replace `[0, len)` of `region` with a private mapping of the image and
/// reset `[len, prev_accessible)` to inaccessible zero pages.
fn map_into(
    region: &mut RawRegion,
    image: &Image,
    len: usize,
    prev_accessible: usize,
) -> Result<(), MemoryError> {
    if len > region.total_bytes || prev_accessible > region.total_bytes {
        return Err(MemoryError::Region(
            "file image mapping exceeds reservation".to_string(),
        ));
    }
    if len > 0 {
        let offset = libc::off_t::try_from(image.offset)
            .map_err(|_| MemoryError::Region("file image offset overflow".to_string()))?;
        // SAFETY: `[region.addr, region.addr + len)` lies inside the reservation
        // owned by `region` (checked above), so MAP_FIXED only replaces pages we
        // own. The caller holds `&mut` access to the buffer, so no guest or
        // borrowed slice is reading these pages during the swap. The file was
        // checked to cover `offset + len` bytes before the image was created and
        // the mapping keeps the file object alive until it is unmapped.
        let mapped = unsafe {
            libc::mmap(
                region.addr as *mut libc::c_void,
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_FIXED,
                image.file.as_raw_fd(),
                offset,
            )
        };
        if mapped == libc::MAP_FAILED {
            return Err(map_error("mmap of hibernation image failed"));
        }
    }
    if prev_accessible > len {
        // SAFETY: same reservation as above; the tail becomes fresh
        // inaccessible zero pages so a later grow cannot see stale bytes.
        let mapped = unsafe {
            libc::mmap(
                (region.addr + len) as *mut libc::c_void,
                prev_accessible - len,
                libc::PROT_NONE,
                libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_FIXED,
                -1,
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            return Err(map_error("tail reset after image mapping failed"));
        }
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
        let page = region::page::size() as u64;
        if !offset.is_multiple_of(page) {
            return Err(MemoryError::InvalidMemory {
                reason: format!("image offset {offset} is not aligned to {page}"),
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
        let mut out = Self::allocate(reservation_pages, used_pages)?;
        let image = Arc::new(Image { file, offset });
        map_into(&mut out.region, &image, len, len)?;
        out.file_view = Some(FileView {
            image,
            original: AtomicBool::new(true),
        });
        Ok(out)
    }

    /// True while this buffer is an unmodified private mapping of an image file.
    pub fn is_file_backed(&self) -> bool {
        self.original_file().is_some()
    }

    fn original_file(&self) -> Option<&Arc<Image>> {
        let view = self.file_view.as_ref()?;
        (!self.zero_on_drop && view.original.load(Ordering::Relaxed)).then_some(&view.image)
    }

    /// Another private mapping of the same file. Returns `None` if this buffer
    /// is not an unmodified file mapping.
    pub(super) fn file_fork(&self) -> Option<Result<Self, MemoryError>> {
        let image = self.original_file()?;
        Some(Self::map_file_private(
            Arc::clone(&image.file),
            image.offset,
            self.used_pages,
            self.used_pages,
        ))
    }

    /// Rewind this working buffer by mapping `src`'s file instead of copying.
    /// Returns `None` if `src` is not an unmodified file mapping.
    pub(super) fn file_overwrite(&mut self, src: &Self) -> Option<Result<(), MemoryError>> {
        let image = src.original_file()?;
        let len = src.byte_len();
        let prev = self.byte_len();
        let result = map_into(&mut self.region, image, len, prev);
        // The working buffer is writable by the guest, so it never claims to
        // equal the file.
        self.file_view = None;
        if result.is_ok() {
            self.used_pages = src.used_pages;
        }
        Some(result)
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
