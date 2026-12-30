//! A private file view can only differ from its immutable origin where Linux
//! installed a private page or swapped it out. Reading pagemap leaves other
//! workers' write tracking alone. Never interpret a general anonymous heap
//! or a private view of a different file this way.

use super::{Arc, CowMemoryBuffer, File, FileExt, Image, View};
use std::sync::OnceLock;

// Documentation/admin-guide/mm/pagemap.rst. Physical page numbers are unused.
const PRESENT: u64 = 1 << 63;
const SWAPPED: u64 = 1 << 62;
const FILE_OR_SHARED: u64 = 1 << 61;
const ENTRY: usize = size_of::<u64>();
const READ_BYTES: usize = 4096;
// Bound both scratch space and the number of kernel calls under fragmentation.
// A single run can still cover the entire heap.
const MAX_RUNS: usize = 64;
// Retaining a range copies bytes without a separate discard syscall. Give
// those ranges a 4 KiB scratch budget. The per-rewind syscall limit is unchanged.
pub(super) const MAX_SNAPSHOT_RUNS: usize = 4096 / size_of::<(usize, usize)>();

fn private(entry: u64) -> bool {
    entry & SWAPPED != 0 || entry & (PRESENT | FILE_OR_SHARED) == PRESENT
}

struct Reader {
    owner: u32,
    fd: File,
}

impl Reader {
    fn current(origin: &Arc<Image>) -> Option<&'static Self> {
        static READER: OnceLock<Option<Reader>> = OnceLock::new();
        READER.get_or_init(|| Self::probe(origin)).as_ref()
    }

    fn probe(origin: &Arc<Image>) -> Option<Self> {
        let fd = File::open("/proc/self/pagemap").ok()?;
        let page = region::page::size();
        let (mapped, _view) = View::map(Arc::clone(origin), page, page, page)?;
        let offset = (mapped.addr / page * ENTRY) as u64;
        let mut buf = [0; ENTRY];
        // SAFETY: this temporary private mapping is exactly one readable and
        // writable page of a sealed image. No other pointer to it was published.
        let ptr = mapped.addr as *mut u8;
        let byte = unsafe { ptr.read_volatile() };
        fd.read_exact_at(&mut buf, offset).ok()?;
        if u64::from_ne_bytes(buf) & (PRESENT | FILE_OR_SHARED) != (PRESENT | FILE_OR_SHARED) {
            return None;
        }
        // SAFETY: the private probe mapping is still live and exclusively held.
        unsafe { ptr.write_volatile(!byte) };
        fd.read_exact_at(&mut buf, offset).ok()?;
        private(u64::from_ne_bytes(buf)).then(|| Self {
            owner: std::process::id(),
            fd,
        })
    }

    fn runs(&self, address: usize, len: usize, output: &mut [(usize, usize)]) -> Option<usize> {
        let page = region::page::size();
        // A descriptor inherited across fork still describes the old process.
        if self.owner != std::process::id()
            || !address.is_multiple_of(page)
            || !len.is_multiple_of(page)
        {
            return None;
        }
        let offset = (address / page * ENTRY) as u64;
        let mut bytes = [0; READ_BYTES];
        let mut first = None;
        let mut used = 0;
        let mut pos = 0;
        while pos < len {
            let count = ((len - pos) / page * ENTRY).min(bytes.len());
            let part = bytes.get_mut(..count)?;
            self.fd
                .read_exact_at(part, offset + (pos / page * ENTRY) as u64)
                .ok()?;
            for entry in part.as_chunks::<ENTRY>().0 {
                if private(u64::from_ne_bytes(*entry)) {
                    first.get_or_insert(pos);
                } else if let Some(start) = first.take() {
                    *output.get_mut(used)? = (start, pos);
                    used += 1;
                }
                pos += page;
            }
        }
        if let Some(start) = first {
            *output.get_mut(used)? = (start, pos);
            used += 1;
        }
        Some(used)
    }
}

pub(super) fn private_ranges(
    src: &CowMemoryBuffer,
    image: &Arc<Image>,
) -> Option<Box<[(usize, usize)]>> {
    let mut runs = [(0, 0); MAX_SNAPSHOT_RUNS];
    let count = Reader::current(image)?.runs(src.region.addr, src.byte_len(), &mut runs)?;
    Some(runs[..count].into())
}

impl CowMemoryBuffer {
    pub(in crate::cow_memory) fn restore_dirty(&mut self, src: &Self) -> Option<usize> {
        if !self.shares_origin(src) {
            return None;
        }
        let reader = Reader::current(src.original_image()?)?;
        let mut runs = [(0, 0); MAX_RUNS];
        let count = reader.runs(self.region.addr, self.byte_len(), &mut runs)?;
        let mut bytes = 0;
        for &(start, end) in &runs[..count] {
            if !self.discard(start, end) {
                // The caller will reset the full view, including earlier runs.
                return None;
            }
            bytes += end - start;
        }
        Some(bytes / region::page::size())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CowLinearMemory;
    use wasmer_types::{MemoryStyle, MemoryType, ModuleHash, Pages, WASM_PAGE_SIZE};

    fn snapshot(host_pages: usize) -> CowMemoryBuffer {
        let bytes = host_pages * region::page::size();
        let n = Pages::try_from_pages(bytes.div_ceil(WASM_PAGE_SIZE) as u32).expect("page count");
        let mut initial = CowMemoryBuffer::allocate(n, n).expect("allocate");
        initial.write_bytes(0, b"abc").expect("header");
        initial
            .write_bytes(initial.byte_len() - 1, b"z")
            .expect("trailer");
        initial.fork_cow().expect("image")
    }

    #[test]
    fn swap_and_private_flags_are_conservative() {
        assert!(!private(0));
        assert!(!private(1 << 55)); // A newly mapped page may already be soft-dirty.
        assert!(!private(PRESENT | FILE_OR_SHARED));
        assert!(private(PRESENT));
        assert!(private(SWAPPED));
        assert!(private(SWAPPED | FILE_OR_SHARED));
    }

    #[test]
    fn unavailable_or_inherited_reader_cannot_report_a_clean_heap() {
        let page = region::page::size();
        let mut reader = Reader {
            owner: std::process::id(),
            fd: File::open("/dev/null").expect("empty file"),
        };
        assert_eq!(reader.runs(page, page, &mut []), None);
        assert_eq!(reader.runs(page, page - 1, &mut []), None);
        assert_eq!(reader.runs(1, page, &mut []), None);
        reader.fd = super::super::freeze(&[0; 2 * ENTRY])
            .expect("zero file")
            .file
            .try_clone()
            .expect("test fd");
        assert_eq!(reader.runs(page, page, &mut []), Some(0));
        reader.owner = 0;
        assert_eq!(reader.runs(page, page, &mut []), None);
    }

    #[test]
    fn coalesce_across_read_boundaries_and_keep_other_pages_resident() {
        let page = region::page::size();
        let boundary = READ_BYTES / ENTRY;
        let image = snapshot(boundary + 16);
        let mut child = image.fork_cow().expect("child");
        let reader =
            Reader::current(image.original_image().expect("origin")).expect("probed pagemap");
        let len = child.byte_len();
        let digest = ModuleHash::sha256(image.as_slice());
        assert_eq!(ModuleHash::sha256(child.as_slice()), digest);
        assert_eq!(
            child.overwrite_dirty_from(&image).expect("unchanged"),
            Some(0)
        );
        let ptr = child.base_ptr();
        for i in [0, boundary - 1, boundary, boundary + 1, len / page - 1] {
            // SAFETY: each offset is a committed byte in this exclusively held child.
            unsafe { ptr.add(i * page).write_volatile(77) };
        }
        let mut runs = [(0, 0); 3];
        assert_eq!(reader.runs(ptr as usize, len, &mut runs), Some(3));
        assert_eq!(
            runs,
            [
                (0, page),
                ((boundary - 1) * page, (boundary + 2) * page),
                (len - page, len)
            ]
        );
        assert_eq!(
            child.overwrite_dirty_from(&image).expect("selective"),
            Some(5)
        );
        let mut buf = [0; ENTRY];
        reader
            .fd
            .read_exact_at(&mut buf, ((ptr as usize / page + 2) * ENTRY) as u64)
            .expect("clean entry");
        assert_ne!(u64::from_ne_bytes(buf) & PRESENT, 0);
        assert_eq!(child.base_ptr(), ptr);
        assert_eq!(ModuleHash::sha256(child.as_slice()), digest);
        assert_eq!(child.overwrite_dirty_from(&image).expect("second"), Some(0));
    }

    #[test]
    fn fragmented_ranges_fall_back_before_any_partial_reset() {
        let page = region::page::size();
        let image = snapshot(2 * MAX_RUNS + 2);
        let mut child = image.fork_cow().expect("child");
        for i in 0..=MAX_RUNS {
            child.write_bytes(i * 2 * page, &[99]).expect("write");
        }
        assert_eq!(child.restore_dirty(&image), None);
        assert_eq!(child.as_slice()[0], 99);
        assert_eq!(child.overwrite_dirty_from(&image).expect("complete"), None);
        assert_eq!(child.as_slice(), image.as_slice());
        child.write_bytes(0, b"x").expect("write");
        assert_eq!(child.overwrite_dirty_from(&image).expect("small"), Some(1));
        child.set_zero_on_drop(true);
        assert_eq!(child.overwrite_dirty_from(&image).expect("scrub"), None);
        assert!(child.zero_on_drop());
    }

    #[test]
    fn guest_writes_reset_on_their_own_branch_only() {
        let image = snapshot(32);
        let pages = image.used_pages();
        let ty = MemoryType::new(pages, Some(pages), false).expect("type");
        std::thread::scope(|scope| {
            for id in 1..=4 {
                let root = &image;
                scope.spawn(move || {
                    let memory = CowLinearMemory::from_snapshot(
                        root,
                        ty,
                        pages,
                        MemoryStyle::Dynamic {
                            offset_guard_size: 0,
                        },
                    )
                    .expect("memory");
                    let base = memory.base_ptr();
                    for n in 0..256 {
                        let i = (n * 1279) % root.byte_len();
                        memory.with_slice_mut(|bytes| bytes[i] ^= id);
                        assert_eq!(memory.rewind_dirty_from(root).expect("rewind"), Some(1));
                        memory.with_slice(|bytes| assert_eq!(bytes[i], root.as_slice()[i]));
                        assert_eq!(memory.base_ptr(), base);
                    }
                    memory.with_slice(|bytes| assert_eq!(bytes, root.as_slice()));
                });
            }
        });
    }
}
