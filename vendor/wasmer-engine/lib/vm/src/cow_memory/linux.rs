//! A sealed file for a paused heap and private mappings of its original bytes.
//! Only install fixed mappings into a fresh reservation. Never replace an
//! existing guest's published base address with a newly allocated region.

use super::{Arc, CowMemoryBuffer, Pages, RawRegion};
use std::fs::File;
use std::ops::Range;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicBool, Ordering};

// Keep sparse startup metadata bounded even for alternating nonzero pages.
const MAX_INITIAL_RUNS: usize = 64;

struct Image {
    file: File,
    initialized: Box<[Range<usize>]>,
}

pub(super) struct View {
    image: Arc<Image>,
    len: usize,
    // An escaped raw pointer can still write after a subsequent restore. This
    // bit only changes from true to false, even when the bytes agree again.
    original: AtomicBool,
}

fn freeze(bytes: &[u8]) -> Option<Arc<Image>> {
    // SAFETY: a static C string, no writable shared mappings and no inherited fd.
    let fd = unsafe {
        libc::memfd_create(
            c"wasmer-snapshot".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: the successful call returned a new owned file descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    file.set_len(bytes.len() as u64).ok()?;
    // Keep holes in sparse zero-filled heaps. Coalesce adjacent nonzero pages
    // into a single write without allocating a second copy of the payload.
    let page_bytes = region::page::size();
    let mut initialized = Vec::new();
    let mut write = |range: Range<usize>| -> Option<()> {
        file.write_all_at(&bytes[range.clone()], range.start as u64)
            .ok()?;
        if initialized.len() < MAX_INITIAL_RUNS {
            initialized.push(range);
        } else {
            // Include holes between excess runs in the last startup clear.
            initialized.last_mut()?.end = range.end;
        }
        Some(())
    };
    let mut start = None;
    for (i, chunk) in bytes.chunks(page_bytes).enumerate() {
        let offset = i * page_bytes;
        if chunk.iter().any(|&byte| byte != 0) {
            start.get_or_insert(offset);
        } else if let Some(first) = start.take() {
            write(first..offset)?;
        }
    }
    if let Some(first) = start {
        write(first..bytes.len())?;
    }
    let seals = libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_WRITE | libc::F_SEAL_SEAL;
    // SAFETY: the fd belongs to file and the third argument is a valid seal mask.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, seals) } < 0 {
        return None;
    }
    Some(Arc::new(Image {
        file,
        initialized: initialized.into_boxed_slice(),
    }))
}

impl View {
    pub(super) fn expose(&self) {
        self.original.store(false, Ordering::Relaxed);
    }

    fn map(
        image: Arc<Image>,
        len: usize,
        accessible: usize,
        reserved: usize,
    ) -> Option<(RawRegion, Self)> {
        if len == 0
            || len > accessible
            || accessible > reserved
            || !len.is_multiple_of(region::page::size())
        {
            return None;
        }
        let region = RawRegion::allocate(reserved, accessible).ok()?;
        let address = region.addr as *mut libc::c_void;
        // SAFETY: the whole page-aligned prefix is in a new private reservation
        // and has no aliases. The sealed file cannot shrink. On error the
        // unpublished reservation drops, and the caller can still copy instead.
        let mapped = unsafe {
            libc::mmap(
                address,
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_FIXED,
                image.file.as_raw_fd(),
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            return None;
        }
        Some((
            region,
            Self {
                image,
                len,
                original: AtomicBool::new(true),
            },
        ))
    }
}

impl CowMemoryBuffer {
    fn original_image(&self) -> Option<&Arc<Image>> {
        let view = self.view.as_ref()?;
        (!self.zero_on_drop && view.len == self.byte_len() && view.original.load(Ordering::Relaxed))
            .then_some(&view.image)
    }

    pub(super) fn linux_snapshot(&self) -> Option<Self> {
        let len = self.byte_len();
        if self.zero_on_drop || len == 0 {
            return None;
        }
        let file = self
            .original_image()
            .cloned()
            .or_else(|| freeze(self.as_slice()))?;
        let (region, view) = View::map(file, len, len, len)?;
        Some(Self {
            region,
            view: Some(view),
            file_view: None,
            used_pages: self.used_pages,
            reservation_pages: self.used_pages,
            offset_guard_size: 0,
            zero_on_drop: false,
        })
    }

    /// Install a private view before this buffer is handed to the guest.
    pub(super) fn share_initial(&mut self, src: &Self, used: Pages) -> bool {
        let Some(file) = src.original_image() else {
            return false;
        };
        let accessible = used.bytes().0;
        if self.zero_on_drop || used > self.reservation_pages {
            return false;
        }
        let Some((region, view)) = View::map(
            Arc::clone(file),
            accessible.min(src.byte_len()),
            accessible,
            self.region.total_bytes,
        ) else {
            return false;
        };
        self.region = region;
        self.used_pages = used;
        self.view = Some(view);
        true
    }

    /// Run before the new buffer or its pointer leaves the allocator. Startup
    /// code must see zeroes, even if the future parent contains secrets.
    pub(super) fn start_blank(&mut self, src: &Self) -> Result<bool, super::MemoryError> {
        let Some(image) = src.original_image() else {
            return Ok(false);
        };
        if self.used_pages != src.used_pages || !self.share_initial(src, self.used_pages) {
            return Ok(false);
        }
        // A truncated image can share a longer file, including its run list.
        let len = self.byte_len();
        for run in &image.initialized {
            if run.start >= len {
                break;
            }
            self.zero_range(run.start, run.end.min(len) - run.start)?;
        }
        Ok(true)
    }

    fn shares_origin(&self, src: &Self) -> bool {
        let (Some(view), Some(file)) = (&self.view, src.original_image()) else {
            return false;
        };
        !self.zero_on_drop
            && Arc::ptr_eq(file, &view.image)
            && src.byte_len() == view.len
            && self.byte_len() == view.len
    }

    pub(super) fn restore_original(&mut self, src: &Self) -> bool {
        self.shares_origin(src) && self.discard(0, self.byte_len())
    }

    fn discard(&mut self, start: usize, end: usize) -> bool {
        if start >= end || end > self.byte_len() {
            return false;
        }
        // SAFETY: the entire range is still a private mapping of this exact
        // immutable file. The caller has exclusive access to the paused guest.
        // A failed discard falls back to a complete copy from the source.
        unsafe {
            libc::madvise(
                (self.region.addr + start) as *mut libc::c_void,
                end - start,
                libc::MADV_DONTNEED,
            ) == 0
        }
    }
}

mod dirty;

#[cfg(test)]
mod measurement;
#[cfg(test)]
mod tests;
