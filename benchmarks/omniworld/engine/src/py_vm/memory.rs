//! Native hosts may access guest bytes only while holding the linear memory guard.
use super::{GuestCtx, VfsStat};
use std::ops::Range;

impl GuestCtx {
    #[inline]
    pub(super) fn write_bytes(&self, start: usize, bytes: &[u8]) -> Option<()> {
        self.mem.with_slice_mut(|mem| {
            mem.get_mut(start..start.checked_add(bytes.len())?)?
                .copy_from_slice(bytes);
            Some(())
        })
    }

    pub(super) fn write_cstr(&self, start: usize, bytes: &[u8]) -> Option<()> {
        self.mem.with_slice_mut(|mem| {
            let end = start.checked_add(bytes.len())?;
            let dst = mem.get_mut(start..=end)?;
            dst[..bytes.len()].copy_from_slice(bytes);
            dst[bytes.len()] = 0;
            Some(())
        })
    }

    #[inline]
    pub(super) fn write_u16(&self, ptr: u32, val: u16) -> Option<()> {
        self.write_bytes(ptr as usize, &val.to_le_bytes())
    }

    #[inline]
    pub(super) fn write_u32(&self, ptr: u32, val: u32) -> Option<()> {
        self.write_bytes(ptr as usize, &val.to_le_bytes())
    }

    #[inline]
    pub(super) fn write_u64(&self, ptr: u32, val: u64) -> Option<()> {
        self.write_bytes(ptr as usize, &val.to_le_bytes())
    }

    pub(super) fn read_u32(&self, ptr: u32) -> Option<u32> {
        self.mem.with_slice(|mem| {
            let bytes = mem.get(ptr as usize..)?.first_chunk::<4>()?;
            Some(u32::from_le_bytes(*bytes))
        })
    }

    pub(super) fn read_str(&self, ptr: u32, len: u32) -> Option<String> {
        self.mem.with_slice(|mem| {
            let bytes = mem.get(ptr as usize..)?.get(..len as usize)?;
            Some(String::from_utf8_lossy(bytes).into_owned())
        })
    }

    pub(super) fn write_filestat(&self, buf: u32, st: &VfsStat) -> Option<()> {
        let mut bytes = [0; 64];
        let fields = [
            1,
            st.ino,
            u64::from(st.filetype),
            st.nlink,
            st.size,
            st.mtime_ns,
            st.mtime_ns,
            st.mtime_ns,
        ];
        for (dest, value) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(fields) {
            dest.copy_from_slice(&value.to_le_bytes());
        }
        self.write_bytes(buf as usize, &bytes)
    }

    pub(super) fn zero_bytes(&self, ptr: i32, len: usize) -> Option<()> {
        self.mem.with_slice_mut(|mem| {
            mem.get_mut(ptr as u32 as usize..)?.get_mut(..len)?.fill(0);
            Some(())
        })
    }
}

// Snapshot descriptors before I/O. Overlapping destinations must not rewrite
// the descriptor of a later buffer, and the guard cannot span a VFS call.
pub(super) struct IoBuffers {
    parts: Vec<Range<usize>>,
    pub(super) capacity: usize,
}

impl IoBuffers {
    pub(super) fn read(c: &GuestCtx, ptr: i32, count: i32, result: i32) -> Option<Self> {
        c.mem.with_slice(|mem| {
            mem.get(result as u32 as usize..)?.get(..4)?;
            let size = (count as u32 as usize).checked_mul(8)?;
            let table = if size == 0 {
                &[][..]
            } else {
                mem.get(ptr as u32 as usize..)?.get(..size)?
            };
            let mut parts = Vec::new();
            parts.try_reserve_exact(size / 8).ok()?;
            let mut capacity = 0u32;
            for entry in table.as_chunks::<8>().0 {
                let start = u32::from_le_bytes(*entry.first_chunk()?) as usize;
                let len = u32::from_le_bytes(*entry.last_chunk()?);
                capacity = capacity.checked_add(len)?;
                let range = start..start.checked_add(len as usize)?;
                if len != 0 {
                    mem.get(range.clone())?;
                    parts.push(range);
                }
            }
            Some(Self {
                parts,
                capacity: capacity as usize,
            })
        })
    }

    pub(super) fn gather(self, c: &GuestCtx) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        data.try_reserve_exact(self.capacity).ok()?;
        c.mem.with_slice(|mem| {
            for range in self.parts {
                data.extend_from_slice(mem.get(range)?);
            }
            Some(data)
        })
    }

    pub(super) fn scatter(self, c: &GuestCtx, data: &[u8]) -> Option<usize> {
        c.mem.with_slice_mut(|mem| {
            let mut offset = 0;
            for range in self.parts {
                if offset == data.len() {
                    break;
                }
                let len = range.len().min(data.len() - offset);
                mem.get_mut(range)?[..len].copy_from_slice(&data[offset..offset + len]);
                offset += len;
            }
            Some(offset)
        })
    }
}
