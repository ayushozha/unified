//! ENG-19: zero-copy host buffers mapped inside a guest's linear memory.
//!
//! A wasm32 guest can only address its own linear memory, so zero copy means the host's
//! physical pages must appear inside that memory. The guest reserves a landing range with its
//! own allocator; the host maps its buffer's pages over the range with `mach_vm_remap`.
//!
//! Only pages that lie entirely inside the granted host range are mapped, so no neighbouring
//! host byte can become visible. A range that does not start or end on a host page boundary has
//! at most two partial pages; those bytes are copied and reported in
//! [`HostViewGrant::copied_bytes`].
//!
//! * [`HostViewAccess::ReadOnlySnapshot`] maps copy-on-write pages. The guest sees the bytes as
//!   of the grant. Guest writes stay private and never reach the host. Snapshots, forks and
//!   rewinds keep working because the pages are ordinary private guest memory.
//! * [`HostViewAccess::SharedReadWrite`] shares the physical pages. It needs a page-aligned host
//!   range. While one is live, snapshots, rewinds and copies of the memory are refused with
//!   [`MemoryError::UnsupportedOperation`], and releasing it maps fresh zero pages over the range.
//!
//! macOS only for now; other platforms return [`HostViewError::Unsupported`].

use super::{CowLinearMemory, CowMemoryState};
use std::sync::atomic::{AtomicU64, Ordering};
use wasmer_types::MemoryError;

/// How the guest may use the host bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostViewAccess {
    /// Copy-on-write pages: the guest reads the bytes as of the grant; the host buffer never changes.
    ReadOnlySnapshot,
    /// Shared pages: guest writes are visible to the host and the other way around.
    SharedReadWrite,
}

/// A live mapping returned by [`CowLinearMemory::map_host_view`]. Release it with
/// [`CowLinearMemory::release_host_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[must_use = "a shared view blocks snapshots until it is released"]
pub struct HostViewGrant {
    id: u64,
    guest_offset: usize,
    len: usize,
    mapped_guest_offset: usize,
    mapped_bytes: usize,
    copied_bytes: usize,
    access: HostViewAccess,
}

impl HostViewGrant {
    /// Guest address (offset in linear memory) of the first granted byte.
    pub fn guest_offset(&self) -> usize {
        self.guest_offset
    }
    /// Number of granted bytes.
    pub fn len(&self) -> usize {
        self.len
    }
    /// True when the grant covers no bytes (never returned by `map_host_view`).
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// Bytes mapped by the kernel without any CPU copy.
    pub fn mapped_bytes(&self) -> usize {
        self.mapped_bytes
    }
    /// Bytes copied by the CPU (partial head and tail pages only).
    pub fn copied_bytes(&self) -> usize {
        self.copied_bytes
    }
    /// The access mode of this view.
    pub fn access(&self) -> HostViewAccess {
        self.access
    }
}

/// Typed failures of [`CowLinearMemory::map_host_view`] and [`CowLinearMemory::release_host_view`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HostViewError {
    /// The requested length was zero.
    #[error("host view length must be positive")]
    Empty,
    /// The guest range does not fit inside the committed linear memory.
    #[error("guest range {guest_offset}+{len} exceeds linear memory of {memory_len} bytes")]
    OutOfBounds {
        /// Requested guest offset.
        guest_offset: usize,
        /// Requested length.
        len: usize,
        /// Committed linear memory length.
        memory_len: usize,
    },
    /// The host range wraps the address space.
    #[error("host range overflows the address space")]
    HostOverflow,
    /// Guest and host addresses differ in their offset within a host page.
    #[error(
        "guest offset {guest_offset} and host address {host_addr:#x} differ modulo the {page_size}-byte page"
    )]
    LandingMisaligned {
        /// Requested guest offset.
        guest_offset: usize,
        /// Host buffer address.
        host_addr: usize,
        /// Host page size.
        page_size: usize,
    },
    /// Shared views need a page-aligned host start and length.
    #[error("shared views need a {page_size}-byte aligned host start and length")]
    SharedNotPageAligned {
        /// Host page size.
        page_size: usize,
    },
    /// The guest range overlaps a live view.
    #[error("guest range overlaps live host view {0}")]
    Overlap(u64),
    /// The grant was already released or belongs to another memory.
    #[error("unknown or released host view {0}")]
    UnknownGrant(u64),
    /// This platform has no implementation.
    #[error("host views are not supported: {0}")]
    Unsupported(&'static str),
    /// A kernel call failed; the guest range is left with zero pages.
    #[error("{op} failed with kern_return {code}")]
    Kernel {
        /// The failed call.
        op: &'static str,
        /// Its return code.
        code: i32,
    },
    /// The memory lock was poisoned by an earlier panic.
    #[error("linear memory lock poisoned")]
    Poisoned,
}

#[derive(Debug)]
pub(super) struct LiveView {
    id: u64,
    guest_offset: usize,
    len: usize,
    mapped_guest_offset: usize,
    mapped_bytes: usize,
    access: HostViewAccess,
}

static NEXT_VIEW_ID: AtomicU64 = AtomicU64::new(1);

/// Returns the smallest guest offset at or after `region_start` whose position in a host page
/// matches `host_ptr`, which is what [`CowLinearMemory::map_host_view`] requires. Reserve at
/// least `len + host page size` guest bytes starting at `region_start`.
pub fn host_view_landing_offset(region_start: usize, host_ptr: *const u8) -> Option<usize> {
    let page = region::page::size();
    let want = host_ptr as usize % page;
    let have = region_start % page;
    region_start.checked_add((want + page - have) % page)
}

impl CowMemoryState {
    pub(super) fn live_shared_views(&self) -> usize {
        self.host_views
            .iter()
            .filter(|v| v.access == HostViewAccess::SharedReadWrite)
            .count()
    }

    pub(super) fn refuse_if_shared(&self, what: &str) -> Result<(), MemoryError> {
        match self.live_shared_views() {
            0 => Ok(()),
            n => Err(MemoryError::UnsupportedOperation {
                message: format!("ENG-19: cannot {what} while {n} shared host view(s) are live"),
            }),
        }
    }

    /// Unmap every live shared view. Used before the buffer drops so a SEC-23 scrub can never
    /// write zeros into host-owned pages.
    pub(super) fn detach_shared_views(&mut self) {
        let base = self.buf.base_ptr() as usize;
        self.host_views.retain(|v| {
            if v.access == HostViewAccess::SharedReadWrite && v.mapped_bytes > 0 {
                // SAFETY: the range was mapped by `map_host_view` inside this memory's own
                // reservation, which is still alive while `self.buf` exists.
                let _ = unsafe { platform::zero(base + v.mapped_guest_offset, v.mapped_bytes) };
                false
            } else {
                true
            }
        });
    }
}

impl CowLinearMemory {
    /// Map `len` host bytes at `host_ptr` into this memory at `guest_offset`.
    ///
    /// The guest offset must share the host address's offset within a host page whenever at
    /// least one full page is mapped (see [`host_view_landing_offset`]). Partial head and tail
    /// pages are copied. The guest range must lie inside the committed memory and must not
    /// overlap another live view. Call between guest calls, never while a guest thread runs.
    ///
    /// # Safety
    /// `host_ptr..host_ptr+len` must be readable memory of this process for the duration of the
    /// call, and for [`HostViewAccess::SharedReadWrite`] the caller must expect guest writes to
    /// appear in it until the view is released. After the call returns, the guest mapping holds
    /// its own reference to the pages, so freeing the host buffer cannot make guest accesses
    /// reach unmapped or reused host memory.
    pub unsafe fn map_host_view(
        &self,
        guest_offset: usize,
        host_ptr: *const u8,
        len: usize,
        access: HostViewAccess,
    ) -> Result<HostViewGrant, HostViewError> {
        if len == 0 {
            return Err(HostViewError::Empty);
        }
        platform::supported()?;
        let mut g = self
            .inner
            .state
            .lock()
            .map_err(|_| HostViewError::Poisoned)?;
        let memory_len = g.buf.byte_len();
        let guest_end = guest_offset
            .checked_add(len)
            .filter(|end| *end <= memory_len)
            .ok_or(HostViewError::OutOfBounds {
                guest_offset,
                len,
                memory_len,
            })?;
        if let Some(v) = g
            .host_views
            .iter()
            .find(|v| guest_offset < v.guest_offset + v.len && v.guest_offset < guest_end)
        {
            return Err(HostViewError::Overlap(v.id));
        }
        let page = region::page::size();
        let host = host_ptr as usize;
        let host_end = host.checked_add(len).ok_or(HostViewError::HostOverflow)?;
        if access == HostViewAccess::SharedReadWrite
            && (!host.is_multiple_of(page) || !len.is_multiple_of(page))
        {
            return Err(HostViewError::SharedNotPageAligned { page_size: page });
        }
        let first_full = host
            .checked_next_multiple_of(page)
            .ok_or(HostViewError::HostOverflow)?;
        let last_full = host_end - host_end % page;
        let mapped_bytes = last_full.saturating_sub(first_full);
        if mapped_bytes > 0 && guest_offset % page != host % page {
            return Err(HostViewError::LandingMisaligned {
                guest_offset,
                host_addr: host,
                page_size: page,
            });
        }
        let base = g.buf.base_ptr() as usize;
        let head = if mapped_bytes == 0 {
            len
        } else {
            first_full - host
        };
        let mapped_guest_offset = guest_offset + head;
        if mapped_bytes > 0 {
            // SAFETY: `base + mapped_guest_offset` is page aligned (same page offset as
            // `first_full`, and the reservation base is page aligned); the range ends inside the
            // committed memory checked above; `first_full..last_full` lies inside the host range
            // the caller vouched for. The state lock serializes this with grow/rewind/snapshot.
            unsafe {
                platform::remap(
                    base + mapped_guest_offset,
                    first_full,
                    mapped_bytes,
                    access == HostViewAccess::ReadOnlySnapshot,
                )?;
            }
        }
        let tail = if mapped_bytes == 0 {
            0
        } else {
            host_end - last_full
        };
        // SAFETY: source bytes lie inside the caller's readable host range; destinations lie
        // inside committed linear memory (bounds checked above) and never overlap the host range
        // because the guest reservation is memory this crate allocated.
        unsafe {
            std::ptr::copy_nonoverlapping(host_ptr, (base + guest_offset) as *mut u8, head);
            std::ptr::copy_nonoverlapping(
                last_full as *const u8,
                (base + mapped_guest_offset + mapped_bytes) as *mut u8,
                tail,
            );
        }
        let id = NEXT_VIEW_ID.fetch_add(1, Ordering::Relaxed);
        g.host_views.push(LiveView {
            id,
            guest_offset,
            len,
            mapped_guest_offset,
            mapped_bytes,
            access,
        });
        Ok(HostViewGrant {
            id,
            guest_offset,
            len,
            mapped_guest_offset,
            mapped_bytes,
            copied_bytes: head + tail,
            access,
        })
    }

    /// Release a view. A shared view's range is replaced with zero pages so the guest can no
    /// longer reach host memory. A read-only view is already private guest memory, so its
    /// bytes are left in place (a rewind may have reassigned that range to other guest data).
    pub fn release_host_view(&self, grant: HostViewGrant) -> Result<(), HostViewError> {
        let mut g = self
            .inner
            .state
            .lock()
            .map_err(|_| HostViewError::Poisoned)?;
        let index = g
            .host_views
            .iter()
            .position(|v| v.id == grant.id)
            .ok_or(HostViewError::UnknownGrant(grant.id))?;
        let view = g.host_views.swap_remove(index);
        if view.access == HostViewAccess::SharedReadWrite && view.mapped_bytes > 0 {
            let base = g.buf.base_ptr() as usize;
            // SAFETY: the range was mapped by `map_host_view` in this reservation; shared views
            // block rewinds and snapshots, so the range still holds exactly that mapping.
            unsafe { platform::zero(base + view.mapped_guest_offset, view.mapped_bytes)? };
        }
        Ok(())
    }

    /// Number of live [`HostViewAccess::SharedReadWrite`] views.
    pub fn live_shared_host_views(&self) -> usize {
        self.inner.state.lock().map_or(0, |g| g.live_shared_views())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::HostViewError;

    pub(super) fn supported() -> Result<(), HostViewError> {
        Ok(())
    }

    fn kernel((op, code): (&'static str, i32)) -> HostViewError {
        HostViewError::Kernel { op, code }
    }

    pub(super) unsafe fn remap(
        dst: usize,
        src: usize,
        len: usize,
        copy: bool,
    ) -> Result<(), HostViewError> {
        // SAFETY: forwarded from the caller.
        unsafe { super::super::os_cow::remap_fixed(dst, src, len, copy) }.map_err(kernel)
    }

    pub(super) unsafe fn zero(dst: usize, len: usize) -> Result<(), HostViewError> {
        // SAFETY: forwarded from the caller.
        unsafe { super::super::os_cow::zero_fixed(dst, len) }.map_err(kernel)
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::HostViewError;

    const WHY: &str =
        "ENG-19 maps host pages with mach_vm_remap; Linux needs a memfd-backed buffer";

    pub(super) fn supported() -> Result<(), HostViewError> {
        Err(HostViewError::Unsupported(WHY))
    }

    pub(super) unsafe fn remap(_: usize, _: usize, _: usize, _: bool) -> Result<(), HostViewError> {
        Err(HostViewError::Unsupported(WHY))
    }

    pub(super) unsafe fn zero(_: usize, _: usize) -> Result<(), HostViewError> {
        Err(HostViewError::Unsupported(WHY))
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
