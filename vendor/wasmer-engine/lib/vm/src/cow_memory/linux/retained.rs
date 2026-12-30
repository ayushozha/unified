//! Live snapshots can keep their private pages on the sealed parent mapping.
//! The list describes only a newly constructed, unexposed view.

use super::{Arc, CowMemoryBuffer, View, dirty};
use crate::MemoryError;

impl CowMemoryBuffer {
    pub(in crate::cow_memory) fn retain_private(&self) -> Option<Self> {
        // File-backed memory has its own snapshot path in `file_fork`.
        if self.file_view.is_some() {
            return None;
        }
        let source = self.view.as_ref()?;
        let len = self.byte_len();
        if self.zero_on_drop || len == 0 || len != source.len || self.original_image().is_some() {
            return None;
        }
        let changes = dirty::private_ranges(self, &source.image)?;
        let (region, mut view) = View::map(Arc::clone(&source.image), len, len, len)?;
        let mut out = Self {
            region,
            view: None,
            file_view: None,
            used_pages: self.used_pages,
            reservation_pages: self.used_pages,
            offset_guard_size: 0,
            zero_on_drop: false,
        };
        // No pointer has left the constructor. Install the change list only
        // after the last byte has been copied, including new zero-filled pages.
        out.copy_ranges(self, &changes).ok()?;
        view.changes = changes;
        out.view = Some(view);
        Some(out)
    }

    pub(super) fn copy_ranges(
        &mut self,
        src: &Self,
        changes: &[(usize, usize)],
    ) -> Result<(), MemoryError> {
        for &(start, end) in changes {
            self.write_bytes(start, &src.as_slice()[start..end])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
