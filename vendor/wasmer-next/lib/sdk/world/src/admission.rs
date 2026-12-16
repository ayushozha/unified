//! Shared limits for outstanding batch work, including queued lanes.

use super::Error;
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

/// Share a single lane and memory limit across any number of pools.
/// A completed operation releases its lanes. Idle snapshots do not reserve lanes.
#[derive(Clone, Debug)]
pub struct PoolAdmission(Arc<Limits>);

#[derive(Debug)]
struct Limits {
    outstanding: AtomicUsize,
    max_lanes: usize,
    max_memory_bytes: Option<u64>,
}

pub(super) struct Reservation<'a> {
    limits: &'a Limits,
    lanes: usize,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.limits
            .outstanding
            .fetch_sub(self.lanes, Ordering::Relaxed);
    }
}

impl PoolAdmission {
    /// The lane limit includes running and queued work. An optional process
    /// memory threshold checks RSS, plus physical footprint on macOS.
    pub fn new(max_lanes: usize, max_memory_bytes: Option<u64>) -> Result<Self, Error> {
        if max_lanes == 0 || max_memory_bytes == Some(0) {
            return Err(Error::Config("admission limits must be positive"));
        }
        Ok(Self(Arc::new(Limits {
            outstanding: AtomicUsize::new(0),
            max_lanes,
            max_memory_bytes,
        })))
    }

    /// Instantaneous count of lanes reserved by all clones of this guard.
    pub fn outstanding(&self) -> usize {
        self.0.outstanding.load(Ordering::Relaxed)
    }

    pub(super) fn reserve(&self, lanes: usize) -> Result<Reservation<'_>, Error> {
        let limits = &self.0;
        // Only the count is shared. It never publishes guest state.
        limits
            .outstanding
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |active| {
                active.checked_add(lanes).filter(|&n| n <= limits.max_lanes)
            })
            .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "pool lane limit reached"))?;
        let reservation = Reservation { limits, lanes };
        if let Some(cap) = limits.max_memory_bytes
            && memory_bytes()? >= cap
        {
            return Err(
                io::Error::new(io::ErrorKind::WouldBlock, "pool memory limit reached").into(),
            );
        }
        Ok(reservation)
    }
}

#[cfg(target_os = "macos")]
fn memory_bytes() -> io::Result<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: This process supplies aligned, exclusive space for one v2 result.
    // Only read the initialized fields when Darwin reports success.
    let data = unsafe {
        if libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V2,
            usage.as_mut_ptr().cast(),
        ) != 0
        {
            return Err(io::Error::last_os_error());
        }
        usage.assume_init()
    };
    Ok(data.ri_resident_size.max(data.ri_phys_footprint))
}

#[cfg(any(target_os = "linux", test))]
fn resident_bytes(status: &[u8]) -> io::Result<u64> {
    // The process name need not be UTF-8. Decode only the RSS row.
    status
        .split(|&b| b == b'\n')
        .find_map(|row| row.strip_prefix(b"VmRSS:"))
        .and_then(|row| std::str::from_utf8(row).ok())
        .and_then(|value| value.trim().strip_suffix(" kB"))
        .and_then(|kb| kb.trim().parse::<u64>().ok())
        .and_then(|kb| kb.checked_mul(1024))
        .filter(|&n| n > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid process RSS"))
}

#[cfg(target_os = "linux")]
fn memory_bytes() -> io::Result<u64> {
    resident_bytes(&std::fs::read("/proc/self/status")?)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn memory_bytes() -> io::Result<u64> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "process memory unavailable",
    ))
}

#[cfg(test)]
mod tests;
