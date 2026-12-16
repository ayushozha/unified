//! Allocates shared pixel storage for macOS producers.

use std::ffi::c_void;
use std::ptr::NonNull;

unsafe extern "C" {
    fn wasmer_gui_surface_iosurface_create(width: u32, height: u32, zeroed: bool) -> *mut c_void;
    fn wasmer_gui_surface_iosurface_release(surface: *mut c_void);
}

/// How to initialize the pixels in a new [`IoSurface`].
#[derive(Clone, Copy)]
pub enum IoSurfaceInit {
    /// The producer supplies the initial contents. Initialize every pixel
    /// before an importer that assumes initialized storage can read it.
    Producer,
    /// Initialize the storage to transparent black before returning.
    Zeroed,
}

/// An owned IOSurface reference. Enable the `iosurface` feature on macOS.
///
/// The allocation owns the storage only. The producer imports it into its
/// rendering API and synchronizes its writes before handing a
/// [`RetainedMetalBacking`](crate::RetainedMetalBacking) to the presenter.
pub struct IoSurface(NonNull<c_void>);

// SAFETY: IOSurface references can be retained and released on any thread.
// This type grants no safe access to the pixels.
unsafe impl Send for IoSurface {}
unsafe impl Sync for IoSurface {}

impl IoSurface {
    /// Allocates a nonplanar RGBA8 surface tagged as sRGB. Dimensions are
    /// in pixels. Returns `None` for zero dimensions or if allocation or
    /// initialization fails.
    pub fn new_rgba8(width: u32, height: u32, init: IoSurfaceInit) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        // SAFETY: the helper returns an owned IOSurfaceCreate reference.
        let raw = unsafe {
            wasmer_gui_surface_iosurface_create(
                width,
                height,
                matches!(init, IoSurfaceInit::Zeroed),
            )
        };
        NonNull::new(raw).map(Self)
    }

    /// Borrows the native `IOSurfaceRef`. Keep this owner alive while using
    /// the pointer, or retain a separate reference in the importer.
    pub fn as_raw(&self) -> NonNull<c_void> {
        self.0
    }
}

impl Drop for IoSurface {
    fn drop(&mut self) {
        // SAFETY: this instance owns the reference passed to the helper.
        unsafe { wasmer_gui_surface_iosurface_release(self.0.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        fn IOSurfaceGetWidth(surface: *mut c_void) -> usize;
        fn IOSurfaceGetHeight(surface: *mut c_void) -> usize;
        fn IOSurfaceGetPixelFormat(surface: *mut c_void) -> u32;
        fn IOSurfaceGetAllocSize(surface: *mut c_void) -> usize;
        fn IOSurfaceGetBaseAddress(surface: *mut c_void) -> *const u8;
        fn IOSurfaceLock(surface: *mut c_void, options: u32, seed: *mut u32) -> i32;
        fn IOSurfaceUnlock(surface: *mut c_void, options: u32, seed: *mut u32) -> i32;
    }

    #[test]
    fn zeroed_surface_has_initialized_rgba8_storage() {
        const READ_ONLY: u32 = 1;
        let backing = IoSurface::new_rgba8(17, 9, IoSurfaceInit::Zeroed).unwrap();
        let raw = backing.as_raw().as_ptr();
        // SAFETY: the owner is live and the storage is read under a lock.
        let (size, format, all_zero) = unsafe {
            let size = (IOSurfaceGetWidth(raw), IOSurfaceGetHeight(raw));
            let format = IOSurfaceGetPixelFormat(raw);
            assert_eq!(IOSurfaceLock(raw, READ_ONLY, std::ptr::null_mut()), 0);
            let base = IOSurfaceGetBaseAddress(raw);
            let all_zero = !base.is_null()
                && std::slice::from_raw_parts(base, IOSurfaceGetAllocSize(raw))
                    .iter()
                    .all(|&byte| byte == 0);
            assert_eq!(IOSurfaceUnlock(raw, READ_ONLY, std::ptr::null_mut()), 0);
            (size, format, all_zero)
        };
        assert_eq!(size, (17, 9));
        assert_eq!(format, u32::from_be_bytes(*b"RGBA"));
        assert!(all_zero);
    }
}
