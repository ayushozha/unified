//! A private file view can only differ from its immutable origin where Linux
//! installed a private page or swapped it out. Reading pagemap leaves other
//! workers' write tracking alone. Never interpret a general anonymous heap
//! or a private view of a different file this way.

use super::{Arc, CowMemoryBuffer, File, FileExt, View};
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

fn private(entry: u64) -> bool {
    entry & SWAPPED != 0 || entry & (PRESENT | FILE_OR_SHARED) == PRESENT
}

struct Reader {
    owner: u32,
    fd: File,
}

impl Reader {
    fn current(origin: &Arc<File>) -> Option<&'static Self> {
        static READER: OnceLock<Option<Reader>> = OnceLock::new();
        READER.get_or_init(|| Self::probe(origin)).as_ref()
    }

    fn probe(origin: &Arc<File>) -> Option<Self> {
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

impl CowMemoryBuffer {
    pub(in crate::cow_memory) fn restore_dirty(&mut self, src: &Self) -> Option<usize> {
        if !self.shares_origin(src) {
            return None;
        }
        let reader = Reader::current(src.original_file()?)?;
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
