//! Bounded storage for copies of paused linear memories.

use super::{Arc, CowLinearMemory, CowMemoryBuffer, MemoryError, Pages};
use std::sync::TryLockError;

/// Fixed set of reusable virtual memory regions and reference-counted handles.
///
/// Allocate one per worker and trust boundary. Idle buffers retain the previous
/// contents until overwritten or the pool is dropped. Only a successfully
/// captured prefix is exposed. A slot stays busy while a strong or weak handle
/// exists outside this pool. Dropping the pool does not invalidate live copies.
///
/// Preallocation covers the mapping and handle. Platform-specific remapping,
/// copying and page faults can still happen during a capture.
#[derive(Debug)]
pub struct CowSnapshotPool {
    slots: Vec<Arc<CowMemoryBuffer>>,
    next: usize,
}

impl CowSnapshotPool {
    /// Reserve `capacity` slots, each large enough for `pages` Wasm pages.
    /// The regions start with no accessible pages. Both arguments must be positive.
    pub fn new(capacity: usize, pages: Pages) -> Result<Self, MemoryError> {
        if capacity == 0 || pages == Pages::ZERO {
            return Err(MemoryError::InvalidMemory {
                reason: "snapshot slots and pages must be positive".into(),
            });
        }
        let mut slots = Vec::new();
        slots
            .try_reserve_exact(capacity)
            .map_err(|e| MemoryError::Region(e.to_string()))?;
        for _ in 0..capacity {
            slots.push(Arc::new(CowMemoryBuffer::allocate(pages, Pages::ZERO)?));
        }
        Ok(Self { slots, next: 0 })
    }

    /// Capture a paused memory. Returns `Ok(None)` when the memory is
    /// borrowed or all slots are held.
    /// Never falls back to allocating another buffer. For zero-on-drop
    /// memory use [`CowLinearMemory::snapshot_cow`] so the last owner can scrub it.
    pub fn try_capture(
        &mut self,
        memory: &CowLinearMemory,
    ) -> Result<Option<Arc<CowMemoryBuffer>>, MemoryError> {
        let guard = match memory.inner.state.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Poisoned(_)) => {
                return Err(MemoryError::Generic("linear memory lock poisoned".into()));
            }
        };
        if guard.buf.zero_on_drop() {
            return Err(MemoryError::UnsupportedOperation {
                message: "zero-on-drop memory requires a private snapshot".into(),
            });
        }
        for _ in 0..self.slots.len() {
            let index = self.next;
            self.next = (self.next + 1) % self.slots.len();
            let slot = &mut self.slots[index];
            if let Some(buffer) = Arc::get_mut(slot) {
                buffer.overwrite_cow_from(&guard.buf)?;
                return Ok(Some(Arc::clone(slot)));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LinearMemory;
    use wasmer_types::{MemoryType, WASM_PAGE_SIZE};

    fn pages(n: u32) -> Pages {
        Pages::try_from_pages(n).expect("valid page count")
    }

    fn linear(n: u32) -> CowLinearMemory {
        let ty = MemoryType::new(pages(n), Some(pages(4)), false).expect("type");
        CowLinearMemory::new(ty, pages(4)).expect("working memory")
    }

    #[test]
    fn invalid_shapes_or_oversized_memories_do_not_publish_a_slot() {
        assert!(CowSnapshotPool::new(0, pages(1)).is_err());
        assert!(CowSnapshotPool::new(1, Pages::ZERO).is_err());
        assert!(CowSnapshotPool::new(usize::MAX, pages(1)).is_err());
        let mut pool = CowSnapshotPool::new(1, pages(1)).expect("pool");
        assert!(matches!(
            pool.try_capture(&linear(2)),
            Err(MemoryError::CouldNotGrow { .. })
        ));
        let empty = pool.try_capture(&linear(0)).expect("valid").expect("free");
        assert!(empty.as_slice().is_empty());
    }

    #[test]
    fn held_and_weak_copies_block_reuse() {
        let mut pool = CowSnapshotPool::new(2, pages(1)).expect("pool");
        let mem = linear(1);
        mem.with_slice_mut(|s| s[0] = 31);
        let one = pool.try_capture(&mem).expect("capture").expect("first");
        let addr = one.base_ptr();
        let weak = Arc::downgrade(&one);
        drop(one);
        mem.with_slice_mut(|s| s[0] = 45);
        let two = pool.try_capture(&mem).expect("capture").expect("second");
        assert_ne!(two.base_ptr(), addr);
        assert!(pool.try_capture(&mem).expect("busy").is_none());
        assert_eq!(weak.upgrade().expect("retained").as_slice()[0], 31);
        drop(weak);
        mem.with_slice_mut(|s| s[0] = 61);
        let three = pool.try_capture(&mem).expect("capture").expect("recycled");
        assert_eq!(three.base_ptr(), addr);
        drop(pool);
        assert_eq!(two.as_slice()[0], 45);
        assert_eq!(three.as_slice()[0], 61);
    }

    #[test]
    fn new_occupant_cannot_see_previous_tail() {
        let mut pool = CowSnapshotPool::new(1, pages(4)).expect("pool");
        let mut mem = linear(3);
        mem.with_slice_mut(|s| s.fill(52));
        let first = pool.try_capture(&mem).expect("capture").expect("slot");
        assert_eq!(first.as_slice()[WASM_PAGE_SIZE], 52);
        let address = first.base_ptr();
        drop(first);
        mem.rewind_from(&linear(1).snapshot_cow().expect("small"))
            .expect("shrink");
        let second = pool.try_capture(&mem).expect("capture").expect("slot");
        assert_eq!(second.byte_len(), WASM_PAGE_SIZE);
        assert_eq!(second.base_ptr(), address);
        mem.grow(pages(2)).expect("grow");
        mem.with_slice(|s| assert!(s.iter().all(|&x| x == 0)));
        drop(second);
        let third = pool.try_capture(&mem).expect("capture").expect("slot");
        assert_eq!(third.as_slice().len(), 3 * WASM_PAGE_SIZE);
        assert!(third.as_slice().iter().all(|&x| x == 0));
        drop(third);
        let empty = pool
            .try_capture(&linear(0))
            .expect("capture")
            .expect("slot");
        assert_eq!(empty.byte_len(), 0);
    }

    #[test]
    fn private_data_stays_on_the_drop_scrubbing_path() {
        let mem = linear(1);
        let mut pool = CowSnapshotPool::new(1, pages(1)).expect("pool");
        mem.set_zero_on_drop(true);
        assert!(matches!(
            pool.try_capture(&mem),
            Err(MemoryError::UnsupportedOperation { .. })
        ));
        assert!(mem.snapshot_cow().expect("private").zero_on_drop());
        mem.set_zero_on_drop(false);
        assert!(pool.try_capture(&mem).expect("free").is_some());
    }

    #[test]
    fn paused_memory_must_be_available() {
        let mem = linear(1);
        let mut pool = CowSnapshotPool::new(1, pages(1)).expect("pool");
        mem.with_slice_mut(|_| assert!(pool.try_capture(&mem).expect("busy").is_none()));
        assert!(pool.try_capture(&mem).expect("recovered").is_some());
    }
}
