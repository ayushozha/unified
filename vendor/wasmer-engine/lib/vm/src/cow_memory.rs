//! Hardware Copy-on-Write linear memory (`CowMemoryBuffer` and `CowLinearMemory`).
//!
//! Provides zero-copy Copy-on-Write (`mach_vm_remap(..., copy = TRUE)` on macOS,
//! `mmap` + `mprotect` on Linux/Unix, and `Mmap` fallback on non-Unix platforms)
//! linear memory snapshots and in-place rewinds for high-density sandbox multiplexing
//! (`ENG-15` / `ENG-02`).

use std::cell::UnsafeCell;
use std::fmt;
use std::ptr::NonNull;
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering, compiler_fence};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use wasmer_types::{MemoryError, MemoryStyle, MemoryType, Pages, WASM_PAGE_SIZE};

use crate::memory::LinearMemory;
use crate::threadconditions::{ExpectedValue, NotifyLocation, ThreadConditions, Waiter, WaiterError};
use crate::vmcontext::VMMemoryDefinition;
use crate::VMMemory;

#[cfg(target_os = "macos")]
mod os_cow {
    use std::io;
    use wasmer_types::MemoryError;

    type MachPort = u32;
    type KernReturn = i32;
    type MachVmAddress = u64;
    type MachVmSize = u64;
    type VmProt = i32;
    type VmInherit = u32;

    const KERN_SUCCESS: KernReturn = 0;
    const VM_FLAGS_FIXED: i32 = 0x0000;
    const VM_FLAGS_ANYWHERE: i32 = 0x0001;
    const VM_FLAGS_OVERWRITE: i32 = 0x4000;
    const VM_INHERIT_NONE: VmInherit = 2;
    const VM_PROT_NONE: VmProt = 0x00;
    const VM_PROT_READ: VmProt = 0x01;
    const VM_PROT_WRITE: VmProt = 0x02;
    const VM_PROT_RW: VmProt = VM_PROT_READ | VM_PROT_WRITE;

    unsafe extern "C" {
        static mach_task_self_: MachPort;
        fn mach_vm_allocate(
            target: MachPort,
            address: *mut MachVmAddress,
            size: MachVmSize,
            flags: i32,
        ) -> KernReturn;
        fn mach_vm_deallocate(
            target: MachPort,
            address: MachVmAddress,
            size: MachVmSize,
        ) -> KernReturn;
        fn mach_vm_remap(
            target_task: MachPort,
            target_address: *mut MachVmAddress,
            size: MachVmSize,
            mask: MachVmAddress,
            flags: i32,
            src_task: MachPort,
            src_address: MachVmAddress,
            copy: i32,
            cur_protection: *mut VmProt,
            max_protection: *mut VmProt,
            inheritance: VmInherit,
        ) -> KernReturn;
        fn mach_vm_protect(
            target_task: MachPort,
            address: MachVmAddress,
            size: MachVmSize,
            set_maximum: i32,
            new_protection: VmProt,
        ) -> KernReturn;
    }

    pub(super) struct RawRegion {
        pub(super) addr: usize,
        pub(super) total_bytes: usize,
    }

    impl RawRegion {
        pub(super) fn empty() -> Self {
            Self {
                addr: std::ptr::NonNull::<u8>::dangling().as_ptr() as usize,
                total_bytes: 0,
            }
        }

        pub(super) fn allocate(
            total_bytes: usize,
            accessible_bytes: usize,
        ) -> Result<Self, MemoryError> {
            if total_bytes == 0 {
                return Ok(Self::empty());
            }
            let mut addr: MachVmAddress = 0;
            let kr = unsafe {
                mach_vm_allocate(
                    mach_task_self_,
                    &mut addr,
                    total_bytes as MachVmSize,
                    VM_FLAGS_ANYWHERE,
                )
            };
            if kr != KERN_SUCCESS {
                return Err(MemoryError::Region(format!(
                    "mach_vm_allocate({total_bytes} bytes) failed: kern_return={kr} ({})",
                    io::Error::last_os_error()
                )));
            }
            if accessible_bytes < total_bytes {
                let guard_off = addr + (accessible_bytes as MachVmAddress);
                let guard_len = (total_bytes - accessible_bytes) as MachVmSize;
                let kr_p = unsafe {
                    mach_vm_protect(mach_task_self_, guard_off, guard_len, 0, VM_PROT_NONE)
                };
                if kr_p != KERN_SUCCESS {
                    unsafe {
                        let _ = mach_vm_deallocate(mach_task_self_, addr, total_bytes as MachVmSize);
                    }
                    return Err(MemoryError::Region(format!(
                        "mach_vm_protect(PROT_NONE, {guard_len} bytes) failed: kern_return={kr_p}"
                    )));
                }
            }
            Ok(Self {
                addr: usize::try_from(addr)
                    .map_err(|e| MemoryError::Region(format!("invalid mach address: {e}")))?,
                total_bytes,
            })
        }

        pub(super) fn make_accessible(
            &mut self,
            offset_bytes: usize,
            len_bytes: usize,
        ) -> Result<(), MemoryError> {
            if len_bytes == 0 {
                return Ok(());
            }
            let kr = unsafe {
                mach_vm_protect(
                    mach_task_self_,
                    (self.addr + offset_bytes) as MachVmAddress,
                    len_bytes as MachVmSize,
                    0,
                    VM_PROT_RW,
                )
            };
            if kr != KERN_SUCCESS {
                return Err(MemoryError::Region(format!(
                    "mach_vm_protect(RW, offset={offset_bytes}, len={len_bytes}) failed: kern_return={kr}"
                )));
            }
            Ok(())
        }

        pub(super) fn fork_cow_compact(&self, copy_bytes: usize) -> Result<Self, MemoryError> {
            if copy_bytes == 0 {
                return Ok(Self::empty());
            }
            let out = Self::allocate(copy_bytes, copy_bytes)?;
            let mut dst = out.addr as MachVmAddress;
            let mut cur_prot: VmProt = 0;
            let mut max_prot: VmProt = 0;
            let kr = unsafe {
                mach_vm_remap(
                    mach_task_self_,
                    &mut dst,
                    copy_bytes as MachVmSize,
                    0,
                    VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE,
                    mach_task_self_,
                    self.addr as MachVmAddress,
                    1,
                    &mut cur_prot,
                    &mut max_prot,
                    VM_INHERIT_NONE,
                )
            };
            if kr != KERN_SUCCESS {
                return Err(MemoryError::Region(format!(
                    "mach_vm_remap CoW snapshot ({copy_bytes} bytes) failed: kern_return={kr}"
                )));
            }
            if (cur_prot & VM_PROT_RW) != VM_PROT_RW {
                let kr_p = unsafe {
                    mach_vm_protect(
                        mach_task_self_,
                        out.addr as MachVmAddress,
                        copy_bytes as MachVmSize,
                        0,
                        VM_PROT_RW,
                    )
                };
                if kr_p != KERN_SUCCESS {
                    return Err(MemoryError::Region(format!(
                        "mach_vm_protect(RW) after CoW snapshot failed: kern_return={kr_p}"
                    )));
                }
            }
            Ok(out)
        }

        pub(super) fn overwrite_cow_from(
            &mut self,
            src: &Self,
            src_bytes: usize,
            prev_accessible_bytes: usize,
        ) -> Result<(), MemoryError> {
            if src_bytes > 0 {
                let mut dst = self.addr as MachVmAddress;
                let mut cur_prot: VmProt = 0;
                let mut max_prot: VmProt = 0;
                let kr = unsafe {
                    mach_vm_remap(
                        mach_task_self_,
                        &mut dst,
                        src_bytes as MachVmSize,
                        0,
                        VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE,
                        mach_task_self_,
                        src.addr as MachVmAddress,
                        1,
                        &mut cur_prot,
                        &mut max_prot,
                        VM_INHERIT_NONE,
                    )
                };
                if kr != KERN_SUCCESS {
                    return Err(MemoryError::Region(format!(
                        "mach_vm_remap CoW overwrite ({src_bytes} bytes) failed: kern_return={kr}"
                    )));
                }
                if (cur_prot & VM_PROT_RW) != VM_PROT_RW {
                    let kr_p = unsafe {
                        mach_vm_protect(
                            mach_task_self_,
                            self.addr as MachVmAddress,
                            src_bytes as MachVmSize,
                            0,
                            VM_PROT_RW,
                        )
                    };
                    if kr_p != KERN_SUCCESS {
                        return Err(MemoryError::Region(format!(
                            "mach_vm_protect(RW) after CoW overwrite failed: kern_return={kr_p}"
                        )));
                    }
                }
            }
            if prev_accessible_bytes > src_bytes {
                let mut tail_addr = (self.addr + src_bytes) as MachVmAddress;
                let tail_len = (prev_accessible_bytes - src_bytes) as MachVmSize;
                let kr_a = unsafe {
                    mach_vm_allocate(
                        mach_task_self_,
                        &mut tail_addr,
                        tail_len,
                        VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE,
                    )
                };
                if kr_a != KERN_SUCCESS {
                    return Err(MemoryError::Region(format!(
                        "mach_vm_allocate tail reset ({tail_len} bytes) failed: kern_return={kr_a}"
                    )));
                }
                let kr_p = unsafe {
                    mach_vm_protect(mach_task_self_, tail_addr, tail_len, 0, VM_PROT_NONE)
                };
                if kr_p != KERN_SUCCESS {
                    return Err(MemoryError::Region(format!(
                        "mach_vm_protect(PROT_NONE) tail reset failed: kern_return={kr_p}"
                    )));
                }
            }
            Ok(())
        }

        pub(super) fn remap_prefix_from(
            &mut self,
            src: &Self,
            prefix_bytes: usize,
        ) -> Result<(), MemoryError> {
            if prefix_bytes == 0 {
                return Ok(());
            }
            let mut dst = self.addr as MachVmAddress;
            let mut cur_prot: VmProt = 0;
            let mut max_prot: VmProt = 0;
            let kr = unsafe {
                mach_vm_remap(
                    mach_task_self_,
                    &mut dst,
                    prefix_bytes as MachVmSize,
                    0,
                    VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE,
                    mach_task_self_,
                    src.addr as MachVmAddress,
                    1,
                    &mut cur_prot,
                    &mut max_prot,
                    VM_INHERIT_NONE,
                )
            };
            if kr != KERN_SUCCESS {
                return Err(MemoryError::Region(format!(
                    "mach_vm_remap CoW prefix ({prefix_bytes} bytes) failed: kern_return={kr}"
                )));
            }
            if (cur_prot & VM_PROT_RW) != VM_PROT_RW {
                let kr_p = unsafe {
                    mach_vm_protect(
                        mach_task_self_,
                        self.addr as MachVmAddress,
                        prefix_bytes as MachVmSize,
                        0,
                        VM_PROT_RW,
                    )
                };
                if kr_p != KERN_SUCCESS {
                    return Err(MemoryError::Region(format!(
                        "mach_vm_protect(RW) after CoW prefix remap failed: kern_return={kr_p}"
                    )));
                }
            }
            Ok(())
        }
    }

    impl Drop for RawRegion {
        fn drop(&mut self) {
            if self.total_bytes != 0 {
                unsafe {
                    let _ = mach_vm_deallocate(
                        mach_task_self_,
                        self.addr as MachVmAddress,
                        self.total_bytes as MachVmSize,
                    );
                }
            }
        }
    }

    /// ENG-19: map `len` bytes of this task's pages at `src` over `dst`, then make `dst`
    /// readable and writable. `copy = true` gives a private copy-on-write view;
    /// `copy = false` shares the physical pages with `src`.
    ///
    /// # Safety
    /// `dst` and `src` must be page aligned, `len` a page multiple, `dst..dst+len` must lie
    /// inside a mapping the caller owns, and `src..src+len` must be mapped in this task.
    pub(super) unsafe fn remap_fixed(
        dst: usize,
        src: usize,
        len: usize,
        copy: bool,
    ) -> Result<(), (&'static str, i32)> {
        let mut target = dst as MachVmAddress;
        let mut cur_prot: VmProt = 0;
        let mut max_prot: VmProt = 0;
        // SAFETY: the caller guarantees both ranges are page aligned and mapped; the Mach call
        // validates them again and returns an error code instead of faulting.
        let kr = unsafe {
            mach_vm_remap(
                mach_task_self_,
                &mut target,
                len as MachVmSize,
                0,
                VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE,
                mach_task_self_,
                src as MachVmAddress,
                i32::from(copy),
                &mut cur_prot,
                &mut max_prot,
                VM_INHERIT_NONE,
            )
        };
        if kr != KERN_SUCCESS {
            return Err(("mach_vm_remap", kr));
        }
        if (cur_prot & VM_PROT_RW) != VM_PROT_RW {
            // SAFETY: `dst..dst+len` was just mapped by the call above.
            let kr = unsafe {
                mach_vm_protect(mach_task_self_, dst as MachVmAddress, len as MachVmSize, 0, VM_PROT_RW)
            };
            if kr != KERN_SUCCESS {
                // SAFETY: same range; replace the partly usable mapping with zero pages.
                let _ = unsafe { zero_fixed(dst, len) };
                return Err(("mach_vm_protect", kr));
            }
        }
        Ok(())
    }

    /// ENG-19: replace `dst..dst+len` with fresh, private, zero-filled read-write pages.
    ///
    /// # Safety
    /// `dst` must be page aligned, `len` a page multiple, and the range must lie inside a
    /// mapping the caller owns.
    pub(super) unsafe fn zero_fixed(dst: usize, len: usize) -> Result<(), (&'static str, i32)> {
        let mut addr = dst as MachVmAddress;
        // SAFETY: the caller owns the range; `VM_FLAGS_OVERWRITE` replaces it atomically.
        let kr = unsafe {
            mach_vm_allocate(
                mach_task_self_,
                &mut addr,
                len as MachVmSize,
                VM_FLAGS_FIXED | VM_FLAGS_OVERWRITE,
            )
        };
        if kr != KERN_SUCCESS {
            return Err(("mach_vm_allocate", kr));
        }
        Ok(())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod os_cow {
    use std::{io, ptr, slice};
    use wasmer_types::MemoryError;

    pub(super) struct RawRegion {
        pub(super) addr: usize,
        pub(super) total_bytes: usize,
    }

    impl RawRegion {
        pub(super) fn empty() -> Self {
            Self {
                addr: std::ptr::NonNull::<u8>::dangling().as_ptr() as usize,
                total_bytes: 0,
            }
        }

        pub(super) fn allocate(
            total_bytes: usize,
            accessible_bytes: usize,
        ) -> Result<Self, MemoryError> {
            if total_bytes == 0 {
                return Ok(Self::empty());
            }
            let prot = if accessible_bytes == total_bytes {
                libc::PROT_READ | libc::PROT_WRITE
            } else {
                libc::PROT_NONE
            };
            let ptr = unsafe {
                libc::mmap(
                    ptr::null_mut(),
                    total_bytes,
                    prot,
                    libc::MAP_PRIVATE | libc::MAP_ANON,
                    -1,
                    0,
                )
            };
            if ptr == libc::MAP_FAILED {
                return Err(MemoryError::Region(io::Error::last_os_error().to_string()));
            }
            let mut out = Self {
                addr: ptr as usize,
                total_bytes,
            };
            if accessible_bytes > 0 && accessible_bytes < total_bytes {
                out.make_accessible(0, accessible_bytes)?;
            }
            Ok(out)
        }

        pub(super) fn make_accessible(
            &mut self,
            offset_bytes: usize,
            len_bytes: usize,
        ) -> Result<(), MemoryError> {
            if len_bytes == 0 {
                return Ok(());
            }
            let rc = unsafe {
                libc::mprotect(
                    (self.addr + offset_bytes) as *mut libc::c_void,
                    len_bytes,
                    libc::PROT_READ | libc::PROT_WRITE,
                )
            };
            if rc != 0 {
                return Err(MemoryError::Region(io::Error::last_os_error().to_string()));
            }
            Ok(())
        }

        pub(super) fn fork_cow_compact(&self, copy_bytes: usize) -> Result<Self, MemoryError> {
            if copy_bytes == 0 {
                return Ok(Self::empty());
            }
            let out = Self::allocate(copy_bytes, copy_bytes)?;
            unsafe {
                let src = slice::from_raw_parts(self.addr as *const u8, copy_bytes);
                let dst = slice::from_raw_parts_mut(out.addr as *mut u8, copy_bytes);
                dst.copy_from_slice(src);
            }
            Ok(out)
        }

        pub(super) fn overwrite_cow_from(
            &mut self,
            src: &Self,
            src_bytes: usize,
            prev_accessible_bytes: usize,
        ) -> Result<(), MemoryError> {
            if src_bytes > prev_accessible_bytes {
                self.make_accessible(prev_accessible_bytes, src_bytes - prev_accessible_bytes)?;
            }
            if src_bytes > 0 {
                unsafe {
                    let s = slice::from_raw_parts(src.addr as *const u8, src_bytes);
                    let d = slice::from_raw_parts_mut(self.addr as *mut u8, src_bytes);
                    d.copy_from_slice(s);
                }
            }
            if prev_accessible_bytes > src_bytes {
                let tail_ptr = (self.addr + src_bytes) as *mut libc::c_void;
                let tail_len = prev_accessible_bytes - src_bytes;
                let mapped = unsafe {
                    libc::mmap(
                        tail_ptr,
                        tail_len,
                        libc::PROT_NONE,
                        libc::MAP_PRIVATE | libc::MAP_ANON | libc::MAP_FIXED,
                        -1,
                        0,
                    )
                };
                if mapped == libc::MAP_FAILED {
                    return Err(MemoryError::Region(io::Error::last_os_error().to_string()));
                }
            }
            Ok(())
        }

        pub(super) fn remap_prefix_from(
            &mut self,
            src: &Self,
            prefix_bytes: usize,
        ) -> Result<(), MemoryError> {
            if prefix_bytes > 0 {
                unsafe {
                    let s = slice::from_raw_parts(src.addr as *const u8, prefix_bytes);
                    let d = slice::from_raw_parts_mut(self.addr as *mut u8, prefix_bytes);
                    d.copy_from_slice(s);
                }
            }
            Ok(())
        }
    }

    impl Drop for RawRegion {
        fn drop(&mut self) {
            if self.total_bytes != 0 {
                unsafe {
                    let _ = libc::munmap(self.addr as *mut libc::c_void, self.total_bytes);
                }
            }
        }
    }
}

#[cfg(not(unix))]
mod os_cow {
    use crate::mmap::{Mmap, MmapType};
    use wasmer_types::MemoryError;

    pub(super) struct RawRegion {
        pub(super) addr: usize,
        pub(super) total_bytes: usize,
        mmap: Mmap,
    }

    impl RawRegion {
        pub(super) fn allocate(
            total_bytes: usize,
            accessible_bytes: usize,
        ) -> Result<Self, MemoryError> {
            let mmap =
                Mmap::accessible_reserved(accessible_bytes, total_bytes, None, MmapType::Private, false)
                    .map_err(MemoryError::Region)?;
            let addr = mmap.as_ptr() as usize;
            Ok(Self {
                addr,
                total_bytes,
                mmap,
            })
        }

        pub(super) fn make_accessible(
            &mut self,
            offset_bytes: usize,
            len_bytes: usize,
        ) -> Result<(), MemoryError> {
            if len_bytes == 0 {
                return Ok(());
            }
            self.mmap
                .make_accessible(offset_bytes, len_bytes)
                .map_err(MemoryError::Region)
        }

        pub(super) fn fork_cow_compact(&self, copy_bytes: usize) -> Result<Self, MemoryError> {
            let mut out = Self::allocate(copy_bytes, copy_bytes)?;
            if copy_bytes > 0 {
                out.mmap.as_mut_slice_arbitrary(copy_bytes).copy_from_slice(
                    self.mmap.as_slice_arbitary(copy_bytes),
                );
            }
            Ok(out)
        }

        pub(super) fn overwrite_cow_from(
            &mut self,
            src: &Self,
            src_bytes: usize,
            prev_accessible_bytes: usize,
        ) -> Result<(), MemoryError> {
            if src_bytes > prev_accessible_bytes {
                self.make_accessible(prev_accessible_bytes, src_bytes - prev_accessible_bytes)?;
            }
            if src_bytes > 0 {
                self.mmap
                    .as_mut_slice_arbitrary(src_bytes)
                    .copy_from_slice(src.mmap.as_slice_arbitary(src_bytes));
            }
            if prev_accessible_bytes > src_bytes {
                self.mmap.as_mut_slice_arbitrary(prev_accessible_bytes)[src_bytes..].fill(0);
            }
            Ok(())
        }

        pub(super) fn remap_prefix_from(
            &mut self,
            src: &Self,
            prefix_bytes: usize,
        ) -> Result<(), MemoryError> {
            if prefix_bytes > 0 {
                self.mmap
                    .as_mut_slice_arbitrary(prefix_bytes)
                    .copy_from_slice(src.mmap.as_slice_arbitary(prefix_bytes));
            }
            Ok(())
        }
    }
}

use os_cow::RawRegion;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(unix)]
mod file_image;
#[cfg(unix)]
pub use file_image::{
    FileExtent, drop_file_cache, ensure_hole, host_page_size, prefetch_file_range,
};
mod host_view;
mod pool;
pub use host_view::{
    HOST_VIEW_COPY_BELOW_BYTES, HOST_VIEW_PREFAULT_THREADS, HostViewAccess, HostViewError,
    HostViewGrant, HostViewOptions, host_view_landing_offset,
};
pub use pool::CowSnapshotPool;

static TOTAL_ZDR_SCRUBBED_MEMORY_BYTES: AtomicU64 = AtomicU64::new(0);

/// Point-in-time or working Copy-on-Write linear memory buffer (`ENG-15` / `ENG-02` / `SEC-23`).
///
/// On macOS (`arm64` / `x86_64`), [`Self::fork_cow`] and [`Self::overwrite_cow_from`] use
/// kernel `mach_vm_remap(..., copy = TRUE)` to duplicate or rewind multi-megabyte Wasm heaps
/// in microseconds with zero physical page copies at fork time. When [`Self::set_zero_on_drop`]
/// (`SEC-23` Zero-Data-Retention mode) is enabled, committed accessible pages are deterministically
/// scrubbed to `0x00` with volatile memory barriers prior to OS virtual-memory unmapping.
pub struct CowMemoryBuffer {
    region: RawRegion,
    #[cfg(target_os = "linux")]
    view: Option<linux::View>,
    #[cfg(unix)]
    file_view: Option<file_image::FileView>,
    used_pages: Pages,
    reservation_pages: Pages,
    offset_guard_size: usize,
    zero_on_drop: bool,
}

impl Drop for CowMemoryBuffer {
    fn drop(&mut self) {
        if self.zero_on_drop {
            let _ = self.scrub_committed_bytes();
        }
    }
}

// SAFETY: `RawRegion` stores its base address as a `usize` and owns an independent OS virtual
// memory mapping whose lifecycle is tied exclusively to `CowMemoryBuffer`.
unsafe impl Send for CowMemoryBuffer {}
unsafe impl Sync for CowMemoryBuffer {}

impl fmt::Debug for CowMemoryBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CowMemoryBuffer")
            .field("used_pages", &self.used_pages)
            .field("reservation_pages", &self.reservation_pages)
            .field("offset_guard_size", &self.offset_guard_size)
            .field("zero_on_drop", &self.zero_on_drop)
            .finish()
    }
}

impl CowMemoryBuffer {
    /// Allocates a fresh zero-filled Copy-on-Write buffer reserving `reservation_pages`
    /// with `initial_pages` initially accessible (`READ | WRITE`).
    pub fn allocate(reservation_pages: Pages, initial_pages: Pages) -> Result<Self, MemoryError> {
        Self::allocate_with_guard(reservation_pages, initial_pages, 0)
    }

    /// Allocates a fresh zero-filled Copy-on-Write buffer reserving `reservation_pages` plus
    /// `offset_guard_size` trailing `PROT_NONE` guard bytes.
    pub fn allocate_with_guard(
        reservation_pages: Pages,
        initial_pages: Pages,
        offset_guard_size: usize,
    ) -> Result<Self, MemoryError> {
        Self::allocate_internal(reservation_pages, initial_pages, offset_guard_size, None)
    }

    fn allocate_internal(
        reservation_pages: Pages,
        initial_pages: Pages,
        offset_guard_size: usize,
        min_virtual_bytes: Option<usize>,
    ) -> Result<Self, MemoryError> {
        if initial_pages > reservation_pages {
            return Err(MemoryError::InvalidMemory {
                reason: format!(
                    "initial pages ({}) exceed reservation pages ({})",
                    initial_pages.pages(),
                    reservation_pages.pages()
                ),
            });
        }
        let page_size = region::page::size();
        let guard_aligned = if offset_guard_size == 0 {
            0
        } else {
            offset_guard_size.next_multiple_of(page_size)
        };
        let base_virtual = reservation_pages
            .bytes()
            .0
            .max(min_virtual_bytes.unwrap_or(0));
        let total_bytes = base_virtual
            .checked_add(guard_aligned)
            .ok_or_else(|| MemoryError::Generic("CoW reservation size overflow".to_string()))?;
        let accessible_bytes = initial_pages.bytes().0;
        let region = RawRegion::allocate(total_bytes, accessible_bytes)?;
        Ok(Self {
            region,
            #[cfg(target_os = "linux")]
            view: None,
            #[cfg(unix)]
            file_view: None,
            used_pages: initial_pages,
            reservation_pages,
            offset_guard_size: guard_aligned,
            zero_on_drop: false,
        })
    }

    /// Creates an independent Copy-on-Write snapshot of the currently committed `used_pages`
    /// (`0` physical bytes copied at fork time on macOS via `mach_vm_remap(..., copy = TRUE)`).
    pub fn fork_cow(&self) -> Result<Self, MemoryError> {
        #[cfg(unix)]
        if let Some(mapped) = self.file_fork() {
            return mapped;
        }
        #[cfg(target_os = "linux")]
        if let Some(snapshot) = self.linux_snapshot() {
            return Ok(snapshot);
        }
        let copy_bytes = self.used_pages.bytes().0;
        let region = self.region.fork_cow_compact(copy_bytes)?;
        Ok(Self {
            region,
            #[cfg(target_os = "linux")]
            view: None,
            #[cfg(unix)]
            file_view: None,
            used_pages: self.used_pages,
            reservation_pages: self.used_pages,
            offset_guard_size: 0,
            zero_on_drop: self.zero_on_drop,
        })
    }

    /// Rewinds this working buffer in-place to match `snapshot` via Copy-on-Write remap,
    /// discarding and resetting any pages grown above `snapshot.used_pages()` back to
    /// zero-filled `PROT_NONE`.
    pub fn overwrite_cow_from(&mut self, snapshot: &Self) -> Result<(), MemoryError> {
        if snapshot.used_pages > self.reservation_pages {
            let diff = snapshot.used_pages.pages() - self.reservation_pages.pages();
            return Err(MemoryError::CouldNotGrow {
                current: self.reservation_pages,
                attempted_delta: Pages::try_from_pages(diff).unwrap_or_else(|_| Pages::max_value()),
            });
        }
        #[cfg(unix)]
        if snapshot.is_file_backed() {
            #[cfg(target_os = "linux")]
            {
                self.view = None;
            }
            if let Some(mapped) = self.file_overwrite(snapshot) {
                return mapped;
            }
        }
        #[cfg(target_os = "linux")]
        {
            if self.restore_original(snapshot) {
                return Ok(());
            }
            self.view = None;
        }
        let snap_bytes = snapshot.used_pages.bytes().0;
        let prev_bytes = self.used_pages.bytes().0;
        self.region
            .overwrite_cow_from(&snapshot.region, snap_bytes, prev_bytes)?;
        self.used_pages = snapshot.used_pages;
        Ok(())
    }

    /// Rewind a paused branch, preserving clean resident pages when possible.
    ///
    /// For a private Linux view of the same sealed snapshot, returns the number
    /// of host pages discarded, including any swapped pages. Returns `None`
    /// after a normal full rewind when selective tracking is unavailable.
    /// Prefer [Self::overwrite_cow_from] if the next step reads very little.
    pub fn overwrite_dirty_from(&mut self, snapshot: &Self) -> Result<Option<usize>, MemoryError> {
        #[cfg(target_os = "linux")]
        if let Some(count) = self.restore_dirty(snapshot) {
            return Ok(Some(count));
        }
        self.overwrite_cow_from(snapshot)?;
        Ok(None)
    }

    /// Grows the accessible region of this working buffer up to `new_used_pages`.
    pub fn grow_to(&mut self, new_used_pages: Pages) -> Result<(), MemoryError> {
        if new_used_pages < self.used_pages {
            return Err(MemoryError::InvalidMemory {
                reason: format!(
                    "grow_to target ({}) is smaller than current used_pages ({})",
                    new_used_pages.pages(),
                    self.used_pages.pages()
                ),
            });
        }
        if new_used_pages > self.reservation_pages {
            let diff = new_used_pages.pages() - self.used_pages.pages();
            return Err(MemoryError::CouldNotGrow {
                current: self.used_pages,
                attempted_delta: Pages::try_from_pages(diff).unwrap_or_else(|_| Pages::max_value()),
            });
        }
        let prev_bytes = self.used_pages.bytes().0;
        let next_bytes = new_used_pages.bytes().0;
        #[cfg(unix)]
        if let Some(view) = &self.file_view {
            view.expose();
        }
        if next_bytes > prev_bytes {
            self.region
                .make_accessible(prev_bytes, next_bytes - prev_bytes)?;
            self.used_pages = new_used_pages;
        }
        Ok(())
    }

    /// Number of currently committed WebAssembly [`Pages`] (`64 KiB` each).
    pub fn used_pages(&self) -> Pages {
        self.used_pages
    }

    /// Maximum WebAssembly [`Pages`] this buffer can hold without reallocation.
    pub fn reservation_pages(&self) -> Pages {
        self.reservation_pages
    }

    /// Trailing `PROT_NONE` guard region size in bytes.
    pub fn offset_guard_size(&self) -> usize {
        self.offset_guard_size
    }

    /// Currently committed length in bytes (`used_pages * 65536`).
    pub fn byte_len(&self) -> usize {
        self.used_pages.bytes().0
    }

    /// Base virtual address of this mapping.
    pub fn base_ptr(&self) -> *mut u8 {
        #[cfg(target_os = "linux")]
        if let Some(view) = &self.view {
            view.expose();
        }
        #[cfg(unix)]
        if let Some(view) = &self.file_view {
            view.expose();
        }
        self.region.addr as *mut u8
    }

    /// Read-only slice view over the committed `[0 .. byte_len())` region.
    pub fn as_slice(&self) -> &[u8] {
        let len = self.byte_len();
        if len == 0 {
            return &[];
        }
        // SAFETY: a read-only borrow of the committed prefix does not expose
        // a writable pointer or invalidate a sealed Linux snapshot.
        unsafe { slice::from_raw_parts(self.region.addr as *const u8, len) }
    }

    /// Creates a new Copy-on-Write buffer with `target_used_pages` committed and
    /// `target_reservation_pages` reserved, Copy-on-Write sharing the prefix
    /// `[0 .. min(self.byte_len(), target_used_pages.bytes()))` with `self` while leaving
    /// any newly grown tail `[self.byte_len() .. target_used_pages.bytes())` as un-faulted
    /// zero-fill-on-demand virtual pages (`CHK-14`).
    pub fn fork_cow_resized(
        &self,
        target_used_pages: Pages,
        target_reservation_pages: Pages,
    ) -> Result<Self, MemoryError> {
        let mut out = Self::allocate(target_reservation_pages, target_used_pages)?;
        out.zero_on_drop = self.zero_on_drop;
        #[cfg(target_os = "linux")]
        if out.share_initial(self, target_used_pages) {
            return Ok(out);
        }
        let prefix_bytes = self.byte_len().min(out.byte_len());
        out.region.remap_prefix_from(&self.region, prefix_bytes)?;
        Ok(out)
    }

    /// Enables or disables `SEC-23` Zero-Data-Retention (`zero_on_drop`) mode on this buffer.
    ///
    /// When enabled, dropping this [`CowMemoryBuffer`] deterministically zeroes all committed
    /// accessible bytes (`[0 .. self.byte_len())`) with volatile barriers prior to releasing
    /// the virtual memory region back to the OS kernel.
    pub fn set_zero_on_drop(&mut self, enabled: bool) {
        self.zero_on_drop = enabled;
    }

    /// Builder enabling or disabling `SEC-23` Zero-Data-Retention (`zero_on_drop`) mode.
    pub fn with_zero_on_drop(mut self, enabled: bool) -> Self {
        self.zero_on_drop = enabled;
        self
    }

    /// Returns `true` when `SEC-23` Zero-Data-Retention (`zero_on_drop`) mode is active.
    pub fn zero_on_drop(&self) -> bool {
        self.zero_on_drop
    }

    /// Deterministically zeroes all committed accessible bytes (`[0 .. self.byte_len())`) using
    /// non-elidable volatile page barriers while leaving trailing `PROT_NONE` guard pages
    /// untouched (`SEC-23`), returning the number of scrubbed bytes.
    pub fn scrub_committed_bytes(&mut self) -> usize {
        let len = self.byte_len();
        if len == 0 {
            return 0;
        }
        let ptr = self.base_ptr();
        // SAFETY: `[0 .. len)` is the committed `READ | WRITE` prefix of `self.region`, and
        // `&mut self` guarantees exclusive access to this `CowMemoryBuffer` mapping.
        unsafe {
            std::ptr::write_bytes(ptr, 0, len);
            let step = 4096usize;
            let mut off = 0usize;
            while off < len {
                std::ptr::write_volatile(ptr.add(off), 0u8);
                off += step;
            }
            std::ptr::write_volatile(ptr.add(len - 1), 0u8);
        }
        std::hint::black_box(ptr);
        compiler_fence(Ordering::SeqCst);
        TOTAL_ZDR_SCRUBBED_MEMORY_BYTES.fetch_add(
            u64::try_from(len).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        len
    }

    /// Cumulative bytes scrubbed across the process by [`Self::scrub_committed_bytes`] and
    /// `SEC-23` Zero-Data-Retention `Drop` handlers (for compliance auditing and verification).
    pub fn total_zdr_scrubbed_bytes() -> u64 {
        TOTAL_ZDR_SCRUBBED_MEMORY_BYTES.load(Ordering::Relaxed)
    }

    /// Writes `data` at byte `offset` inside an exclusively owned [`CowMemoryBuffer`] prior to
    /// wrapping it in `Arc` (used by sparse checkpoint hydration and incremental delta patching;
    /// surrounding untouched zero pages remain physically un-faulted in the OS kernel).
    pub fn write_bytes(&mut self, offset: usize, data: &[u8]) -> Result<(), MemoryError> {
        let end = offset
            .checked_add(data.len())
            .ok_or_else(|| MemoryError::Generic("write_bytes offset overflow".to_string()))?;
        let cap = self.byte_len();
        if end > cap {
            return Err(MemoryError::InvalidMemory {
                reason: format!(
                    "write_bytes range [{offset}..{end}) exceeds committed byte_len ({cap})"
                ),
            });
        }
        if !data.is_empty() {
            let dst = unsafe { slice::from_raw_parts_mut(self.base_ptr().add(offset), data.len()) };
            dst.copy_from_slice(data);
        }
        Ok(())
    }

    /// Zeroes `[offset .. offset + len)` inside an exclusively owned [`CowMemoryBuffer`] prior to
    /// wrapping it in `Arc` (used when applying incremental checkpoint deltas where a `4 KiB`
    /// sub-page transitioned from non-zero in the parent to all-zero in the child).
    pub fn zero_range(&mut self, offset: usize, len: usize) -> Result<(), MemoryError> {
        let end = offset
            .checked_add(len)
            .ok_or_else(|| MemoryError::Generic("zero_range offset overflow".to_string()))?;
        let cap = self.byte_len();
        if end > cap {
            return Err(MemoryError::InvalidMemory {
                reason: format!(
                    "zero_range [{offset}..{end}) exceeds committed byte_len ({cap})"
                ),
            });
        }
        if len > 0 {
            let dst = unsafe { slice::from_raw_parts_mut(self.base_ptr().add(offset), len) };
            dst.fill(0);
        }
        Ok(())
    }
}

#[repr(transparent)]
struct SyncVmDefCell(UnsafeCell<VMMemoryDefinition>);

// SAFETY: Mutations to `VMMemoryDefinition` are serialized under `CowMemoryState` mutex.
unsafe impl Send for SyncVmDefCell {}
unsafe impl Sync for SyncVmDefCell {}

struct CowMemoryState {
    buf: CowMemoryBuffer,
    /// Optional inline `VMContext` `VMMemoryDefinition` slot when this `CowLinearMemory` backs
    /// a non-shared locally defined Wasm memory. Cleared automatically on [`VMCowLocalMemory::drop`]
    /// before `VMInstance` frees `VMContext`.
    bound_vmctx_def: Option<NonNull<VMMemoryDefinition>>,
    /// ENG-19 host buffers currently mapped into this memory.
    host_views: Vec<host_view::LiveView>,
    /// ENG-19 background page touch started by the last eager host view, joined before any
    /// operation that can make guest pages inaccessible.
    host_view_prefault: Option<host_view::Prefault>,
}

impl Drop for CowMemoryState {
    fn drop(&mut self) {
        self.settle_host_view_prefault();
        self.detach_shared_views();
    }
}

// SAFETY: `bound_vmctx_def` is accessed exclusively while holding the `CowMemoryInner::state`
// lock and is cleared before the owning `VMInstance` drops.
unsafe impl Send for CowMemoryState {}

struct CowMemoryInner {
    state: Mutex<CowMemoryState>,
    host_vm_def: Box<SyncVmDefCell>,
    decl_ty: MemoryType,
    style: MemoryStyle,
    conditions: ThreadConditions,
}

impl fmt::Debug for CowMemoryInner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CowMemoryInner")
            .field("decl_ty", &self.decl_ty)
            .field("style", &self.style)
            .finish()
    }
}

/// Cloneable, Copy-on-Write-capable [`LinearMemory`] implementation (`ENG-15` / `ENG-02`).
///
/// Supports instant `O(1)` virtual-memory snapshots ([`Self::snapshot_cow`]) and in-place
/// microsecond rewinds ([`Self::rewind_from`]) while maintaining stable `VMMemoryDefinition`
/// pointers for both imported/shared memories and module-defined local memories.
#[derive(Clone, Debug)]
pub struct CowLinearMemory {
    inner: Arc<CowMemoryInner>,
}

impl CowLinearMemory {
    /// Creates a new [`CowLinearMemory`] using `MemoryStyle::Dynamic { offset_guard_size: 0 }`
    /// with capacity up to `reservation_pages`.
    pub fn new(ty: MemoryType, reservation_pages: Pages) -> Result<Self, MemoryError> {
        Self::new_with_style(
            ty,
            reservation_pages,
            MemoryStyle::Dynamic {
                offset_guard_size: 0,
            },
        )
    }

    /// Creates a new [`CowLinearMemory`] matching `style` (`Static` or `Dynamic`) with growth
    /// capacity up to `reservation_pages`.
    pub fn new_with_style(
        ty: MemoryType,
        reservation_pages: Pages,
        style: MemoryStyle,
    ) -> Result<Self, MemoryError> {
        Self::validate_type_and_reservation(&ty, reservation_pages)?;
        let guard_bytes = usize::try_from(style.offset_guard_size()).map_err(|e| {
            MemoryError::Generic(format!("invalid memory style guard size: {e}"))
        })?;
        let min_virtual_bytes = match style {
            MemoryStyle::Static => Some(MemoryStyle::static_bound().bytes().0),
            MemoryStyle::Dynamic { .. } => None,
        };
        let buf = CowMemoryBuffer::allocate_internal(
            reservation_pages,
            ty.minimum(),
            guard_bytes,
            min_virtual_bytes,
        )?;
        let def = VMMemoryDefinition {
            base: buf.base_ptr(),
            current_length: buf.byte_len(),
        };
        Ok(Self {
            inner: Arc::new(CowMemoryInner {
                state: Mutex::new(CowMemoryState {
                    buf,
                    bound_vmctx_def: None,
                    host_views: Vec::new(),
                    host_view_prefault: None,
                }),
                host_vm_def: Box::new(SyncVmDefCell(UnsafeCell::new(def))),
                decl_ty: ty,
                style,
                conditions: ThreadConditions::new(),
            }),
        })
    }

    /// Allocate zeroed memory for module initialization before restoring `snapshot`.
    ///
    /// On Linux a same-size sealed image can back the new private mapping.
    /// Start functions still see a blank heap. Call [Self::rewind_from] after
    /// instantiation to discard their writes and expose the snapshot contents.
    pub fn new_zeroed_for_snapshot(
        snapshot: &CowMemoryBuffer,
        ty: MemoryType,
        reservation_pages: Pages,
        style: MemoryStyle,
    ) -> Result<Self, MemoryError> {
        let mem = Self::new_with_style(ty, reservation_pages, style)?;
        mem.set_zero_on_drop(snapshot.zero_on_drop());
        #[cfg(target_os = "linux")]
        {
            let mut state = mem
                .inner
                .state
                .lock()
                .map_err(|_| MemoryError::Region("new linear memory lock poisoned".into()))?;
            if state.buf.start_blank(snapshot)? {
                mem.publish_definition_locked(&state);
            }
        }
        Ok(mem)
    }

    /// Creates a new working [`CowLinearMemory`] initialized via Copy-on-Write from `snapshot`.
    pub fn from_snapshot(
        snapshot: &CowMemoryBuffer,
        ty: MemoryType,
        reservation_pages: Pages,
        style: MemoryStyle,
    ) -> Result<Self, MemoryError> {
        let effective_res = reservation_pages.max(snapshot.used_pages());
        let mem = Self::new_with_style(ty, effective_res, style)?;
        mem.set_zero_on_drop(snapshot.zero_on_drop());
        #[cfg(target_os = "linux")]
        if ty.maximum().is_none_or(|max| snapshot.used_pages() <= max) {
            let mut state = mem
                .inner
                .state
                .lock()
                .map_err(|_| MemoryError::Region("new linear memory lock poisoned".into()))?;
            if state.buf.share_initial(snapshot, snapshot.used_pages()) {
                mem.publish_definition_locked(&state);
                drop(state);
                return Ok(mem);
            }
        }
        mem.rewind_from(snapshot)?;
        Ok(mem)
    }

    /// Enables or disables `SEC-23` Zero-Data-Retention (`zero_on_drop`) mode on this working
    /// [`CowLinearMemory`] and all future snapshots forked from it.
    pub fn set_zero_on_drop(&self, enabled: bool) {
        self.inner.state.lock().unwrap().buf.set_zero_on_drop(enabled);
    }

    /// Returns `true` if `SEC-23` Zero-Data-Retention (`zero_on_drop`) mode is enabled on this
    /// [`CowLinearMemory`].
    pub fn zero_on_drop(&self) -> bool {
        self.inner.state.lock().unwrap().buf.zero_on_drop()
    }

    /// Creates a [`CowLinearMemory`] bound to a module-defined local `VMContext` slot
    /// (`Tunables::create_vm_memory`).
    ///
    /// Returns both the cloneable [`CowLinearMemory`] handle and the [`VMMemory`] wrapper whose
    /// `Drop` automatically unbinds `vm_definition_location` before `VMInstance` is freed.
    ///
    /// # Safety
    /// - `vm_definition_location` must point to a valid `VMMemoryDefinition` slot inside a live
    ///   `VMInstance`'s `VMContext` when `!ty.is_shared()`.
    pub unsafe fn from_definition(
        ty: &MemoryType,
        style: &MemoryStyle,
        vm_definition_location: NonNull<VMMemoryDefinition>,
        reservation_pages: Pages,
    ) -> Result<(Self, VMMemory), MemoryError> {
        let effective_res = reservation_pages.max(ty.minimum());
        let cow = Self::new_with_style(*ty, effective_res, *style)?;
        if ty.is_shared() {
            Ok((cow.clone(), VMMemory::from_custom(cow)))
        } else {
            {
                let mut g = cow.inner.state.lock().unwrap();
                let def = VMMemoryDefinition {
                    base: g.buf.base_ptr(),
                    current_length: g.buf.byte_len(),
                };
                unsafe {
                    *vm_definition_location.as_ptr() = def;
                }
                g.bound_vmctx_def = Some(vm_definition_location);
            }
            let local_wrapper = VMCowLocalMemory {
                cow: cow.clone(),
                vmctx_def: vm_definition_location,
            };
            Ok((cow, VMMemory(Box::new(local_wrapper))))
        }
    }

    fn validate_type_and_reservation(
        ty: &MemoryType,
        reservation_pages: Pages,
    ) -> Result<(), MemoryError> {
        if ty.minimum() > Pages::max_value() {
            return Err(MemoryError::MinimumMemoryTooLarge {
                min_requested: ty.minimum(),
                max_allowed: Pages::max_value(),
            });
        }
        if let Some(max) = ty.maximum() {
            if max > Pages::max_value() {
                return Err(MemoryError::MaximumMemoryTooLarge {
                    max_requested: max,
                    max_allowed: Pages::max_value(),
                });
            }
            if max < ty.minimum() {
                return Err(MemoryError::InvalidMemory {
                    reason: format!(
                        "the maximum ({} pages) is less than the minimum ({} pages)",
                        max.pages(),
                        ty.minimum().pages()
                    ),
                });
            }
        }
        if reservation_pages > Pages::max_value() {
            return Err(MemoryError::MaximumMemoryTooLarge {
                max_requested: reservation_pages,
                max_allowed: Pages::max_value(),
            });
        }
        if ty.minimum() > reservation_pages {
            return Err(MemoryError::InvalidMemory {
                reason: format!(
                    "minimum pages ({}) exceed CoW reservation pages ({})",
                    ty.minimum().pages(),
                    reservation_pages.pages()
                ),
            });
        }
        Ok(())
    }

    #[inline]
    fn publish_definition_locked(&self, state: &CowMemoryState) {
        let base = state.buf.base_ptr();
        let len = state.buf.byte_len();
        unsafe {
            let host_ptr = NonNull::new_unchecked(self.inner.host_vm_def.0.get());
            (*host_ptr.as_ptr()).base = base;
            VMMemoryDefinition::store_current_length(host_ptr, len);
            if let Some(vmctx_ptr) = state.bound_vmctx_def {
                (*vmctx_ptr.as_ptr()).base = base;
                VMMemoryDefinition::store_current_length(vmctx_ptr, len);
            }
        }
    }

    /// Captures an immutable Copy-on-Write point-in-time snapshot of this memory.
    pub fn snapshot_cow(&self) -> Result<Arc<CowMemoryBuffer>, MemoryError> {
        let g = self.inner.state.lock().unwrap();
        g.refuse_if_shared("snapshot")?;
        #[cfg(target_os = "linux")]
        if let Some(retained) = g.buf.retain_private() {
            return Ok(Arc::new(retained));
        }
        Ok(Arc::new(g.buf.fork_cow()?))
    }

    /// Rewinds this linear memory in-place to `snapshot` via Copy-on-Write remap and updates
    /// its active `VMMemoryDefinition` length atomically.
    pub fn rewind_from(&self, snapshot: &CowMemoryBuffer) -> Result<(), MemoryError> {
        self.rewind_using(snapshot, CowMemoryBuffer::overwrite_cow_from)
    }

    /// Like [Self::rewind_from], retaining clean resident pages where supported.
    /// Returns the number of discarded host pages, or `None` on a full reset.
    /// See [CowMemoryBuffer::overwrite_dirty_from] for the trade-off.
    pub fn rewind_dirty_from(
        &self,
        snapshot: &CowMemoryBuffer,
    ) -> Result<Option<usize>, MemoryError> {
        self.rewind_using(snapshot, CowMemoryBuffer::overwrite_dirty_from)
    }

    fn rewind_using<T>(
        &self,
        snapshot: &CowMemoryBuffer,
        apply: fn(&mut CowMemoryBuffer, &CowMemoryBuffer) -> Result<T, MemoryError>,
    ) -> Result<T, MemoryError> {
        if let Some(max) = self.inner.decl_ty.maximum()
            && snapshot.used_pages() > max
        {
            let diff = snapshot.used_pages().pages() - max.pages();
            return Err(MemoryError::CouldNotGrow {
                current: max,
                attempted_delta: Pages::try_from_pages(diff).unwrap_or_else(|_| Pages::max_value()),
            });
        }
        let mut g = self
            .inner
            .state
            .lock()
            .map_err(|_| MemoryError::Region("linear memory lock poisoned".into()))?;
        g.refuse_if_shared("rewind")?;
        // A rewind can protect pages past the snapshot's length; stop touching them first.
        g.settle_host_view_prefault();
        let result = apply(&mut g.buf, snapshot)?;
        self.publish_definition_locked(&g);
        Ok(result)
    }

    /// Currently committed size in WebAssembly [`Pages`].
    pub fn used_pages(&self) -> Pages {
        self.inner.state.lock().unwrap().buf.used_pages()
    }

    /// Maximum WebAssembly [`Pages`] reserved by this working CoW linear memory.
    pub fn reservation_pages(&self) -> Pages {
        self.inner.state.lock().unwrap().buf.reservation_pages()
    }

    /// Base pointer to the underlying linear memory mapping.
    pub fn base_ptr(&self) -> *mut u8 {
        self.inner.state.lock().unwrap().buf.base_ptr()
    }

    /// Currently committed byte length (`used_pages * 65536`).
    pub fn byte_len(&self) -> usize {
        self.inner.state.lock().unwrap().buf.byte_len()
    }

    /// Executes `f` with a shared byte-slice borrow of the currently committed memory while
    /// holding the internal state lock.
    pub fn with_slice<R>(&self, f: impl FnOnce(&[u8]) -> R) -> R {
        let g = self.inner.state.lock().unwrap();
        f(g.buf.as_slice())
    }

    /// Executes `f` with a mutable byte-slice borrow of the currently committed memory while
    /// holding the internal state lock.
    pub fn with_slice_mut<R>(&self, f: impl FnOnce(&mut [u8]) -> R) -> R {
        let g = self.inner.state.lock().unwrap();
        let len = g.buf.byte_len();
        if len == 0 {
            return f(&mut []);
        }
        let slice = unsafe { slice::from_raw_parts_mut(g.buf.base_ptr(), len) };
        f(slice)
    }
}

impl From<CowLinearMemory> for VMMemory {
    fn from(mem: CowLinearMemory) -> Self {
        Self(Box::new(mem))
    }
}

impl LinearMemory for CowLinearMemory {
    fn ty(&self) -> MemoryType {
        let min = self.used_pages();
        let Ok(out) = MemoryType::new(
            min,
            self.inner.decl_ty.maximum(),
            self.inner.decl_ty.is_shared(),
        );
        out
    }

    fn size(&self) -> Pages {
        self.used_pages()
    }

    fn style(&self) -> MemoryStyle {
        self.inner.style
    }

    fn grow(&mut self, delta: Pages) -> Result<Pages, MemoryError> {
        let mut g = self.inner.state.lock().unwrap();
        let prev = g.buf.used_pages();
        if delta.pages() == 0 {
            return Ok(prev);
        }
        let next = prev
            .checked_add(delta)
            .ok_or(MemoryError::CouldNotGrow {
                current: prev,
                attempted_delta: delta,
            })?;
        if next > Pages::max_value() {
            return Err(MemoryError::CouldNotGrow {
                current: prev,
                attempted_delta: delta,
            });
        }
        if let Some(max) = self.inner.decl_ty.maximum()
            && next > max
        {
            return Err(MemoryError::CouldNotGrow {
                current: prev,
                attempted_delta: delta,
            });
        }
        g.buf.grow_to(next)?;
        self.publish_definition_locked(&g);
        Ok(prev)
    }

    fn grow_at_least(&mut self, min_size: u64) -> Result<(), MemoryError> {
        let cur_bytes = self.byte_len() as u64;
        if cur_bytes < min_size {
            let delta_bytes = min_size - cur_bytes;
            let delta = Pages::from_bytes_rounded_up(delta_bytes).map_err(|err| {
                MemoryError::Generic(format!("could not represent {delta_bytes} in Pages: {err}"))
            })?;
            self.grow(delta)?;
        }
        Ok(())
    }

    fn vmmemory(&self) -> NonNull<VMMemoryDefinition> {
        unsafe { NonNull::new_unchecked(self.inner.host_vm_def.0.get()) }
    }

    fn try_clone(&self) -> Result<Box<dyn LinearMemory + Send + Sync + 'static>, MemoryError> {
        Ok(Box::new(self.clone()))
    }

    fn copy(&self) -> Result<Box<dyn LinearMemory + Send + Sync + 'static>, MemoryError> {
        let snap = self.snapshot_cow()?;
        let res_pages = self.reservation_pages();
        let forked =
            Self::from_snapshot(&snap, self.inner.decl_ty, res_pages, self.inner.style)?;
        Ok(Box::new(forked))
    }

    fn as_cow(&self) -> Option<CowLinearMemory> {
        Some(self.clone())
    }

    unsafe fn do_wait(
        &mut self,
        dst: u32,
        expected: ExpectedValue,
        timeout: Option<Duration>,
        waiter: &Arc<Waiter>,
    ) -> Result<u32, WaiterError> {
        let width: u64 = match expected {
            ExpectedValue::None | ExpectedValue::U32(_) => 4,
            ExpectedValue::U64(_) => 8,
        };
        let memory_base = {
            let g = self.inner.state.lock().unwrap();
            let end = u64::from(dst) + width;
            if !u64::from(dst).is_multiple_of(width) || end > g.buf.byte_len() as u64 {
                return Err(WaiterError::InvalidAddress);
            }
            g.buf.base_ptr()
        };
        let loc = NotifyLocation {
            address: dst,
            memory_base,
        };
        unsafe {
            self.inner
                .conditions
                .clone()
                .do_wait(loc, expected, timeout, waiter)
        }
    }

    fn do_notify(&mut self, dst: u32, count: u32) -> u32 {
        self.inner.conditions.clone().do_notify(dst, count)
    }

    fn thread_conditions(&self) -> Option<&ThreadConditions> {
        Some(&self.inner.conditions)
    }
}

/// Lifecycle wrapper stored in `StoreObjects::memories` when a [`CowLinearMemory`] backs a
/// non-shared locally defined Wasm memory (`VMContext` inline `VMMemoryDefinition`).
#[derive(Debug)]
struct VMCowLocalMemory {
    cow: CowLinearMemory,
    vmctx_def: NonNull<VMMemoryDefinition>,
}

// SAFETY: `vmctx_def` points into the owning `VMInstance`'s `VMContext`, which outlives this
// `VMCowLocalMemory` slot in `StoreObjects::memories` and is unbound in `Drop::drop`.
unsafe impl Send for VMCowLocalMemory {}
unsafe impl Sync for VMCowLocalMemory {}

impl Drop for VMCowLocalMemory {
    fn drop(&mut self) {
        if let Ok(mut g) = self.cow.inner.state.lock()
            && g.bound_vmctx_def == Some(self.vmctx_def)
        {
            g.bound_vmctx_def = None;
        }
    }
}

impl LinearMemory for VMCowLocalMemory {
    fn ty(&self) -> MemoryType {
        self.cow.ty()
    }

    fn size(&self) -> Pages {
        self.cow.size()
    }

    fn style(&self) -> MemoryStyle {
        self.cow.style()
    }

    fn grow(&mut self, delta: Pages) -> Result<Pages, MemoryError> {
        self.cow.grow(delta)
    }

    fn grow_at_least(&mut self, min_size: u64) -> Result<(), MemoryError> {
        self.cow.grow_at_least(min_size)
    }

    fn vmmemory(&self) -> NonNull<VMMemoryDefinition> {
        self.vmctx_def
    }

    fn try_clone(&self) -> Result<Box<dyn LinearMemory + Send + Sync + 'static>, MemoryError> {
        self.cow.try_clone()
    }

    fn copy(&self) -> Result<Box<dyn LinearMemory + Send + Sync + 'static>, MemoryError> {
        self.cow.copy()
    }

    fn as_cow(&self) -> Option<CowLinearMemory> {
        Some(self.cow.clone())
    }

    unsafe fn do_wait(
        &mut self,
        dst: u32,
        expected: ExpectedValue,
        timeout: Option<Duration>,
        waiter: &Arc<Waiter>,
    ) -> Result<u32, WaiterError> {
        unsafe { self.cow.do_wait(dst, expected, timeout, waiter) }
    }

    fn do_notify(&mut self, dst: u32, count: u32) -> u32 {
        self.cow.do_notify(dst, count)
    }

    fn thread_conditions(&self) -> Option<&ThreadConditions> {
        self.cow.thread_conditions()
    }
}

/// Sentinel constant exported so callers can verify `WASM_PAGE_SIZE` alignment of [`CowMemoryBuffer`].
pub const COW_PAGE_ALIGNMENT_BYTES: usize = WASM_PAGE_SIZE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selective_rewind_falls_back_for_unrelated_snapshots_and_obeys_maximum() {
        let one = Pages::try_from_pages(1).expect("one page");
        let two = Pages::try_from_pages(2).expect("two pages");
        let ty = MemoryType::new(one, Some(one), false).expect("type");
        let memory = CowLinearMemory::new(ty, one).expect("memory");
        let mut other = CowMemoryBuffer::allocate(one, one).expect("other");
        other.write_bytes(0, b"new").expect("write");
        let root = other.fork_cow().expect("snapshot");
        let ptr = memory.base_ptr();
        assert_eq!(memory.rewind_dirty_from(&root).expect("full rewind"), None);
        let large = CowMemoryBuffer::allocate(two, two).expect("another memory");
        assert!(matches!(
            memory.rewind_dirty_from(&large),
            Err(MemoryError::CouldNotGrow { .. })
        ));
        assert_eq!(memory.base_ptr(), ptr);
        memory.with_slice(|bytes| assert_eq!(bytes, root.as_slice()));
    }

    #[test]
    fn cow_memory_snapshot_fork_grow_and_shrink_rewind_zeroes_tail() {
        let min = Pages::try_from_pages(2).unwrap();
        let max = Pages::try_from_pages(8).unwrap();
        let res = Pages::try_from_pages(8).unwrap();
        let ty = MemoryType::new(min, Some(max), false).unwrap();
        let mut mem = CowLinearMemory::new(ty, res).unwrap();

        mem.with_slice_mut(|s| {
            s[0..4].copy_from_slice(&0x1122_3344u32.to_le_bytes());
            s[65536..65540].copy_from_slice(&0x5566_7788u32.to_le_bytes());
        });

        let snap = mem.snapshot_cow().unwrap();
        assert_eq!(snap.used_pages(), min);

        // Mutate page 0, grow by 2 pages (to 4 pages), and dirty page 3.
        mem.with_slice_mut(|s| {
            s[0..4].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        });
        let prev = mem.grow(Pages::try_from_pages(2).unwrap()).unwrap();
        assert_eq!(prev, min);
        assert_eq!(mem.used_pages(), Pages::try_from_pages(4).unwrap());
        mem.with_slice_mut(|s| {
            let p3 = 3 * WASM_PAGE_SIZE;
            s[p3..p3 + 4].copy_from_slice(&0xCAFE_BABEu32.to_le_bytes());
        });

        // Exceeding declared maximum (8 pages) must fail cleanly.
        assert!(mem.grow(Pages::try_from_pages(5).unwrap()).is_err());

        // Fork the snapshot independently and verify isolation.
        let forked_snap = snap.fork_cow().unwrap();
        assert_eq!(&forked_snap.as_slice()[0..4], &0x1122_3344u32.to_le_bytes());

        // Rewind working memory back to 2-page snapshot.
        mem.rewind_from(&snap).unwrap();
        assert_eq!(mem.used_pages(), min);
        mem.with_slice(|s| {
            assert_eq!(&s[0..4], &0x1122_3344u32.to_le_bytes());
            assert_eq!(&s[65536..65540], &0x5566_7788u32.to_le_bytes());
        });

        // Regrowing pages 2..4 after rewind MUST expose fresh zero-filled memory (no stale 0xCAFEBABE).
        mem.grow(Pages::try_from_pages(2).unwrap()).unwrap();
        mem.with_slice(|s| {
            let p3 = 3 * WASM_PAGE_SIZE;
            assert_eq!(&s[p3..p3 + 4], &[0, 0, 0, 0]);
        });
    }

    #[test]
    fn cow_local_memory_unbinds_vmctx_definition_on_drop_without_uaf() {
        let min = Pages::try_from_pages(1).unwrap();
        let res = Pages::try_from_pages(4).unwrap();
        let ty = MemoryType::new(min, Some(res), false).unwrap();
        let style = MemoryStyle::Dynamic {
            offset_guard_size: 0,
        };
        let mut fake_vmctx_slot = Box::new(VMMemoryDefinition {
            base: std::ptr::null_mut(),
            current_length: 0,
        });
        let slot_nn = NonNull::from(&mut *fake_vmctx_slot);
        let (mut cow, vm_mem) =
            unsafe { CowLinearMemory::from_definition(&ty, &style, slot_nn, res).unwrap() };
        assert_eq!(fake_vmctx_slot.current_length, WASM_PAGE_SIZE);

        let snap = cow.snapshot_cow().unwrap();
        cow.grow(Pages::ONE).unwrap();
        assert_eq!(fake_vmctx_slot.current_length, 2 * WASM_PAGE_SIZE);

        // Drop `vm_mem` AND free `fake_vmctx_slot` (simulating `Store` / `VMInstance` teardown),
        // then verify surviving `CowLinearMemory` clones can still `rewind_from` and `grow` safely.
        drop(vm_mem);
        drop(fake_vmctx_slot);
        cow.rewind_from(&snap).unwrap();
        assert_eq!(cow.used_pages(), min);
        cow.grow(Pages::ONE).unwrap();
        assert_eq!(cow.used_pages(), Pages::try_from_pages(2).unwrap());
    }
}
