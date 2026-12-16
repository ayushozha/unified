//! The host's anonymous shared memory file: `memfd_create` on Linux (`mm/memfd.c`, a file on
//! the internal shmem mount), and on macOS a POSIX shared memory object unlinked as soon as it
//! is open, so that like a memfd only its descriptors reach it.

use std::{
    fs::File,
    io,
    os::fd::{AsFd, BorrowedFd, FromRawFd, OwnedFd},
};

#[cfg(any(target_os = "linux", target_os = "android"))]
use std::os::unix::fs::{FileExt, MetadataExt};

use crate::{SharedPages, new_id};

// XNU permits only one ftruncate. Reserve the wasm32 address space without
// faulting in any pages. A larger initial object keeps its requested capacity.
#[cfg(target_os = "macos")]
const WASM32_BYTES: u64 = 1 << u32::BITS;

/// [`SharedPages`] in an anonymous host file, which every mapping of it shares.
///
/// On macOS one sparse backing object keeps its identity across growth. Its
/// logical length can grow up to 4 GiB or the original size, whichever is larger.
pub struct Memfd {
    #[cfg(target_os = "macos")]
    length: std::sync::Mutex<u64>,
    #[cfg(target_os = "macos")]
    capacity: u64,
    file: File,
    id: u64,
}

impl Memfd {
    /// A new object of `size` bytes, all zero, which takes host memory only as it is written.
    pub fn new(size: u64) -> io::Result<Self> {
        let file = File::from(create()?);
        #[cfg(target_os = "macos")]
        let capacity = size.max(WASM32_BYTES);
        #[cfg(not(target_os = "macos"))]
        let capacity = size;
        to_off(capacity)?;
        file.set_len(capacity)?;
        Ok(Self {
            #[cfg(target_os = "macos")]
            length: std::sync::Mutex::new(size),
            #[cfg(target_os = "macos")]
            capacity,
            file,
            id: new_id(),
        })
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn create() -> io::Result<OwnedFd> {
    // SAFETY: a NUL-terminated name and flags `memfd_create` knows.
    let fd = unsafe { libc::memfd_create(c"wasixv2-shm".as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a descriptor just opened, owned by nothing else.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[cfg(target_os = "macos")]
fn create() -> io::Result<OwnedFd> {
    // A name nobody else uses (`PSHMNAMLEN` is 31), gone again once the object is open.
    let name = format!("/wasixv2.{}.{}", std::process::id(), new_id());
    let name = std::ffi::CString::new(name).map_err(io::Error::other)?;
    let flags = libc::O_RDWR | libc::O_CREAT | libc::O_EXCL;
    let mode: libc::c_uint = 0o600;
    // SAFETY: a NUL-terminated name; the mode is `shm_open`'s variadic argument.
    let fd = unsafe { libc::shm_open(name.as_ptr(), flags, mode) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a descriptor just opened, owned by nothing else.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: the name created above.
    unsafe { libc::shm_unlink(name.as_ptr()) };
    Ok(fd)
}

#[cfg(target_os = "macos")]
impl Memfd {
    fn length(&self) -> std::sync::MutexGuard<'_, u64> {
        self.length.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `f` on the object's bytes `offset..offset + len`, which must lie inside it unless
    /// empty, through a temporary `MAP_SHARED` mapping. XNU's POSIX shared memory has no `read` or `write`
    /// (`pshmops` in `bsd/kern/posix_shm.c`, and `pread` fails with `ESPIPE`): only `mmap`.
    fn with_mapped(
        &self,
        offset: u64,
        len: usize,
        writable: bool,
        f: impl FnOnce(*mut u8) -> io::Result<()>,
    ) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        if len == 0 {
            return Ok(());
        }
        let end = offset
            .checked_add(len as u64)
            .filter(|&end| end <= self.capacity)
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let page = crate::map::host_page_size() as u64;
        let start = offset - offset % page;
        let aligned_end = end
            .checked_next_multiple_of(page)
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let map_len = usize::try_from(aligned_end - start)
            .map_err(|_| io::Error::from_raw_os_error(libc::EINVAL))?;
        let prot = match writable {
            true => libc::PROT_READ | libc::PROT_WRITE,
            false => libc::PROT_READ,
        };
        let fd = self.file.as_raw_fd();
        // SAFETY: a fresh mapping wherever the host puts it, of the object's own descriptor.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                map_len,
                prot,
                libc::MAP_SHARED,
                fd,
                to_off(start)?,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `offset` lies inside the mapping, which starts at `start`.
        let result = f(unsafe { ptr.cast::<u8>().add((offset - start) as usize) });
        // SAFETY: the mapping made above, which nothing refers to any more.
        unsafe { libc::munmap(ptr, map_len) };
        result
    }

    /// Caller holds the length lock. Query existing host pages in bounded
    /// batches. A sparse truncate must not allocate all the intervening holes.
    fn scan(&self, from: u64, end: u64, clear: bool) -> io::Result<u64> {
        // Darwin sys/mman.h. libc exposes INCORE but omits PAGED_OUT.
        const MINCORE_PAGED_OUT: i32 = 0x20;
        let page = crate::map::host_page_size() as u64;
        let mut start = from - from % page;
        let mut resident = 0;
        let mut flags = [0 as libc::c_char; 1024];
        while start < end {
            let len = (end - start).min(page * flags.len() as u64);
            let entries = &mut flags[..len.div_ceil(page) as usize];
            self.with_mapped(start, len as usize, clear, |ptr| {
                // SAFETY: page-aligned live mapping, one result byte per host page.
                if unsafe { libc::mincore(ptr.cast(), len as usize, entries.as_mut_ptr()) } != 0 {
                    return Err(io::Error::last_os_error());
                }
                for (index, &bits) in entries.iter().enumerate() {
                    let bits = i32::from(bits);
                    if bits & libc::MINCORE_INCORE != 0 {
                        resident += page;
                    }
                    if clear && bits & (libc::MINCORE_INCORE | MINCORE_PAGED_OUT) != 0 {
                        let at = index as u64 * page;
                        let first = at.max(from.saturating_sub(start));
                        let count = (at + page).min(len) - first;
                        // SAFETY: clear only the intersection with this writable page.
                        unsafe { ptr.add(first as usize).write_bytes(0, count as usize) };
                    }
                }
                Ok(())
            })?;
            start += len;
        }
        Ok(resident)
    }
}

impl SharedPages for Memfd {
    fn id(&self) -> u64 {
        self.id
    }

    #[cfg(target_os = "macos")]
    fn size(&self) -> u64 {
        *self.length()
    }

    #[cfg(target_os = "macos")]
    fn resize(&self, size: u64) -> io::Result<()> {
        if size > self.capacity {
            return Err(io::Error::from_raw_os_error(libc::EFBIG));
        }
        let mut length = self.length();
        if size < *length {
            self.scan(size, *length, true)?;
        }
        *length = size;
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    fn size(&self) -> u64 {
        self.file.metadata().map_or(0, |meta| meta.len())
    }

    #[cfg(not(target_os = "macos"))]
    fn resize(&self, size: u64) -> io::Result<()> {
        self.file.set_len(size)
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<()> {
        let mut done = 0;
        while done < buf.len() {
            match self.file.read_at(&mut buf[done..], offset + done as u64)? {
                0 => break,
                n => done += n,
            }
        }
        buf[done..].fill(0);
        Ok(())
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn write_at(&self, data: &[u8], offset: u64) -> io::Result<()> {
        self.file.write_all_at(data, offset)
    }

    #[cfg(target_os = "macos")]
    fn read_at(&self, buf: &mut [u8], offset: u64) -> io::Result<()> {
        let length = self.length();
        let inside = length.saturating_sub(offset).min(buf.len() as u64) as usize;
        let out = buf.as_mut_ptr();
        // SAFETY: `inside` bytes of the mapping into `buf`, which holds at least as many.
        self.with_mapped(offset, inside, false, |at| unsafe {
            std::ptr::copy_nonoverlapping(at, out, inside);
            Ok(())
        })?;
        buf[inside..].fill(0);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn write_at(&self, data: &[u8], offset: u64) -> io::Result<()> {
        let length = self.length();
        if data.len() as u64 > length.saturating_sub(offset) {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        }
        // SAFETY: all of `data` into the mapping, which is as long.
        self.with_mapped(offset, data.len(), true, |at| unsafe {
            std::ptr::copy_nonoverlapping(data.as_ptr(), at, data.len());
            Ok(())
        })
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn punch_hole(&self, offset: u64, len: u64) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let mode = libc::FALLOC_FL_PUNCH_HOLE | libc::FALLOC_FL_KEEP_SIZE;
        let (offset, len) = (to_off(offset)?, to_off(len)?);
        // SAFETY: the object's own descriptor; the range is checked by the host.
        let ret = unsafe { libc::fallocate(self.file.as_raw_fd(), mode, offset, len) };
        match ret {
            0 => Ok(()),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// macOS has no hole punching for shared memory: the bytes are overwritten with zeros.
    #[cfg(target_os = "macos")]
    fn punch_hole(&self, offset: u64, len: u64) -> io::Result<()> {
        let length = self.length();
        let end = offset.saturating_add(len).min(*length);
        if offset < end {
            self.scan(offset, end, true)?;
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn allocated(&self) -> u64 {
        // Darwin's pshm_stat always reports st_blocks = 0.
        self.scan(0, *self.length(), false).unwrap_or(0)
    }

    #[cfg(not(target_os = "macos"))]
    fn allocated(&self) -> u64 {
        // `st_blocks` counts 512-byte units whatever the file system's block size.
        self.file.metadata().map_or(0, |meta| meta.blocks() * 512)
    }

    /// The host's own answer: a memfd's holes are its shmem holes (`shmem_file_llseek`).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn seek(&self, offset: u64, which: crate::Seek) -> io::Result<Option<u64>> {
        use crate::Seek;
        use std::os::fd::AsRawFd;
        let whence = match which {
            Seek::Data => libc::SEEK_DATA,
            Seek::Hole => libc::SEEK_HOLE,
        };
        // Only the result matters: every other access is positioned (`pread`, `pwrite`), so
        // the descriptor's own offset is never used.
        // SAFETY: the object's own descriptor.
        let at = unsafe { libc::lseek(self.file.as_raw_fd(), to_off(offset)?, whence) };
        if at < 0 {
            let err = io::Error::last_os_error();
            return match err.raw_os_error() {
                Some(libc::ENXIO) => Ok(None),
                _ => Err(err),
            };
        }
        Ok(Some(at as u64))
    }

    fn fd(&self) -> Option<BorrowedFd<'_>> {
        Some(self.file.as_fd())
    }
}

fn to_off(value: u64) -> io::Result<libc::off_t> {
    libc::off_t::try_from(value).map_err(|_| io::Error::from_raw_os_error(libc::EFBIG))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: u64 = 65536;

    #[test]
    fn a_new_object_reads_zero_and_keeps_what_is_written() {
        let pages = Memfd::new(2 * PAGE).unwrap();
        assert_eq!(pages.size(), 2 * PAGE);
        pages.write_at(b"shared", PAGE - 3).unwrap();
        let mut buf = [1; 10];
        pages.read_at(&mut buf, PAGE - 5).unwrap();
        assert_eq!(&buf, b"\0\0shared\0\0");
    }

    #[test]
    fn bytes_past_the_end_read_zero() {
        let pages = Memfd::new(PAGE).unwrap();
        pages.write_at(b"xy", PAGE - 2).unwrap();
        let mut buf = [1; 4];
        pages.read_at(&mut buf, PAGE - 2).unwrap();
        assert_eq!(&buf, b"xy\0\0");
    }

    #[test]
    fn a_punched_hole_reads_zero_and_keeps_the_size() {
        let pages = Memfd::new(2 * PAGE).unwrap();
        pages.write_at(&[7; 2 * PAGE as usize], 0).unwrap();
        pages.punch_hole(0, PAGE).unwrap();
        let mut buf = [1; 2];
        pages.read_at(&mut buf, PAGE - 1).unwrap();
        assert_eq!(buf, [0, 7]);
        assert_eq!(pages.size(), 2 * PAGE);
    }

    #[test]
    fn host_memory_is_taken_as_pages_are_written() {
        let pages = Memfd::new(16 * PAGE).unwrap();
        assert_eq!(pages.allocated(), 0);
        pages.write_at(&[1; PAGE as usize], 0).unwrap();
        assert!(pages.allocated() >= PAGE);
        assert!(pages.allocated() < 16 * PAGE);
    }

    #[test]
    fn every_object_has_an_id_of_its_own() {
        let (a, b) = (Memfd::new(PAGE).unwrap(), Memfd::new(PAGE).unwrap());
        assert_ne!(a.id(), b.id());
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    #[test]
    fn seek_finds_written_pages_between_holes() {
        use crate::Seek;
        let pages = Memfd::new(4 * PAGE).unwrap();
        pages.write_at(&[1; PAGE as usize], PAGE).unwrap();
        pages.write_at(&[7; PAGE as usize], 3 * PAGE).unwrap();
        pages.punch_hole(3 * PAGE, PAGE).unwrap();
        assert_eq!(pages.seek(0, Seek::Data).unwrap(), Some(PAGE));
        assert_eq!(pages.seek(PAGE + 5, Seek::Data).unwrap(), Some(PAGE + 5));
        assert_eq!(pages.seek(PAGE, Seek::Hole).unwrap(), Some(2 * PAGE));
        assert_eq!(pages.seek(0, Seek::Hole).unwrap(), Some(0));
        // The punched page is a hole again, up to the end.
        assert_eq!(pages.seek(2 * PAGE, Seek::Data).unwrap(), None);
        assert_eq!(pages.seek(3 * PAGE, Seek::Hole).unwrap(), Some(3 * PAGE));
        assert_eq!(pages.seek(4 * PAGE, Seek::Hole).unwrap(), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn logical_bounds_survive_failed_growth_and_overflow() -> io::Result<()> {
        let p = Memfd::new(0)?;
        p.resize(3)?;
        p.write_at(b"abc", 0)?;
        assert!(p.write_at(b"xy", 2).is_err());
        assert!(p.write_at(b"x", u64::MAX).is_err());
        assert_eq!(
            p.resize(WASM32_BYTES + 1)
                .err()
                .and_then(|e| e.raw_os_error()),
            Some(libc::EFBIG)
        );
        p.punch_hole(u64::MAX, u64::MAX)?;
        assert_eq!(p.size(), 3);
        let mut read = [1; 4];
        p.read_at(&mut read, 0)?;
        assert_eq!(&read, b"abc\0");
        p.read_at(&mut read, u64::MAX)?;
        assert_eq!(read, [0; 4]);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn clearing_sparse_ranges_leaves_holes_unallocated() -> io::Result<()> {
        let p = Memfd::new(0)?;
        let far = 1025 * crate::map::host_page_size() as u64;
        p.resize(far + 9)?;
        p.write_at(b"012345", 0)?;
        p.write_at(b"abcdef", far)?;
        p.punch_hole(2, far + 2)?;
        let mut buf = [1; 6];
        p.read_at(&mut buf, 0)?;
        assert_eq!(&buf, b"01\0\0\0\0");
        p.read_at(&mut buf, far)?;
        assert_eq!(&buf, b"\0\0\0\0ef");
        assert!(p.allocated() <= 2 * crate::map::host_page_size() as u64);
        p.resize(3)?;
        p.resize(far + 9)?;
        p.read_at(&mut buf, far)?;
        assert_eq!(buf, [0; 6]);
        Ok(())
    }

    #[test]
    fn resize_frees_the_tail_and_grows_with_zeros() {
        let pages = Memfd::new(2 * PAGE).unwrap();
        pages.write_at(&[7; 2 * PAGE as usize], 0).unwrap();
        pages.resize(PAGE).unwrap();
        pages.resize(2 * PAGE).unwrap();
        let mut buf = [1; 2];
        pages.read_at(&mut buf, PAGE - 1).unwrap();
        assert_eq!(buf, [7, 0]);
    }
}
