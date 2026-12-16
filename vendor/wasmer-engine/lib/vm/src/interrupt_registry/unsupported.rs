use super::*;
use crate::StoreObjects;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

/// Tracks active Wasm call entries on platforms without signal-page interrupts.
pub struct InterruptInstallGuard(Arc<AtomicUsize>);

impl InterruptInstallGuard {
    /// On unsupported platforms interrupts are not tracked.
    pub fn is_interrupted(&self) -> bool {
        false
    }
}

impl Drop for InterruptInstallGuard {
    #[inline]
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

/// Install interrupt state for the given store.
#[inline]
pub fn install(objects: &StoreObjects) -> Result<InterruptInstallGuard, InstallError> {
    let counter = Arc::clone(objects.fallback_active_entries());
    counter.fetch_add(1, Ordering::Acquire);
    Ok(InterruptInstallGuard(counter))
}

/// Returns whether the given store has been interrupted.
///
/// On unsupported platforms interrupts are not tracked.
#[inline]
pub fn is_interrupted(_objects: &StoreObjects) -> bool {
    false
}

/// Clears nothing: unsupported platforms do not track waits.
pub struct WaitRegistration;

/// On unsupported platforms waits cannot be interrupted.
pub fn register_waiter(
    _objects: &StoreObjects,
    _waiter: &std::sync::Arc<crate::Waiter>,
) -> WaitRegistration {
    WaitRegistration
}
