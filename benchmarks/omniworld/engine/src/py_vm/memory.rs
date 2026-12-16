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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::py_vm::{
        BaseMemFs, CMD_BUF_CAP, KernelState, MachCowSharedMemory, MemoryType, mk_pages,
    };
    use std::sync::Mutex;

    fn context() -> GuestCtx {
        let ty = MemoryType::new(mk_pages(1), Some(mk_pages(2)), true).unwrap();
        GuestCtx {
            mem: MachCowSharedMemory::new(ty, mk_pages(2)).unwrap(),
            table: Mutex::new(None),
            kernel: Mutex::new(KernelState::new(BaseMemFs::empty(), 42)),
            dylink_handles: Mutex::new(None),
        }
    }

    #[test]
    fn end_of_memory_and_recovery() {
        let c = context();
        let last = c.mem.byte_len() as u32 - 4;
        c.write_u32(last, 0x04030201).unwrap();
        assert!(c.write_u64(last, 0).is_none());
        assert!(c.write_cstr(last as usize, b"full").is_none());
        assert!(c.read_str(last, 5).is_none());
        assert!(c.write_bytes(usize::MAX, b"x").is_none());
        assert!(c.zero_bytes(-1, 4).is_none());
        assert_eq!(c.read_u32(last), Some(0x04030201));
        c.write_cstr(last as usize, b"abc").unwrap();
        assert_eq!(c.read_u32(last), Some(u32::from_le_bytes(*b"abc\0")));
    }

    #[test]
    fn overlapping_io_uses_original_descriptors() {
        let c = context();
        // The first destination overlaps the next descriptor.
        for (i, val) in [8, 4, 32, 2].into_iter().enumerate() {
            c.write_u32((i * 4) as u32, val).unwrap();
        }
        let bufs = IoBuffers::read(&c, 0, 2, 40).unwrap();
        assert_eq!(bufs.capacity, 6);
        assert_eq!(bufs.scatter(&c, b"abcdef"), Some(6));
        assert_eq!(c.read_str(8, 4).as_deref(), Some("abcd"));
        assert_eq!(c.read_str(32, 2).as_deref(), Some("ef"));
        c.write_u32(8, 32).unwrap();
        c.write_u32(0, 16).unwrap();
        c.write_bytes(16, b"1234").unwrap();
        assert_eq!(
            IoBuffers::read(&c, 0, 2, 40).unwrap().gather(&c).unwrap(),
            b"1234ef"
        );
    }

    #[test]
    fn validates_all_parts_before_io() {
        let c = context();
        assert!(IoBuffers::read(&c, 0, -1, 0).is_none());
        assert!(IoBuffers::read(&c, -1, 1, 0).is_none());
        assert!(IoBuffers::read(&c, 0, 0, -1).is_none());
        assert_eq!(IoBuffers::read(&c, -1, 0, 0).unwrap().capacity, 0);
        c.write_u32(8, c.mem.byte_len() as u32 - 1).unwrap();
        c.write_u32(12, 2).unwrap();
        assert!(IoBuffers::read(&c, 0, 2, 40).is_none());
        c.write_u32(12, 1).unwrap();
        assert_eq!(IoBuffers::read(&c, 0, 2, 40).unwrap().capacity, 1);
    }

    #[test]
    #[ignore = "requires the checked OmniWorld CPython image"]
    fn validates_commands_before_execution() {
        let (mut pool, mut world) = crate::test_world::python_world();
        let too_long = " ".repeat(CMD_BUF_CAP);
        for invalid in ["marker=1\0", &too_long] {
            assert!(pool.try_exec_python(&mut world, invalid).is_err());
        }
        let (rc, msg) = pool.exec_python(&mut world, "assert 'marker' not in globals()");
        assert_eq!(rc, 0, "{msg}");
        let mut executor = pool.into_world_executor(world);
        assert_ne!(executor.exec_python("marker=2\0").0, 0);
        let (rc, msg) = executor.exec_python("assert 'marker' not in globals()");
        assert_eq!(rc, 0, "{msg}");
    }
}
