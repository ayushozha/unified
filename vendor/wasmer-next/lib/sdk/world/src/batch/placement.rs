//! Worker-local scheduling for a pool that has not yet accepted work.

use super::{Error, ThreadPool};

/// Placement of a persistent native worker. An unsupported request fails
/// construction. The default constructors leave the host policy unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerPlacement {
    /// One logical CPU within the inherited Linux affinity mask.
    Cpu(usize),
    /// macOS quality of service for work requested by a waiting user.
    UserInitiated,
    /// macOS quality of service for longer background work.
    Utility,
}

pub(super) fn configure(pool: &ThreadPool, placements: &[WorkerPlacement]) -> Result<(), Error> {
    if pool.current_num_threads() != placements.len() {
        return Err(Error::Config("one placement per worker required"));
    }
    let mut selected = std::collections::BTreeSet::new();
    for &placement in placements {
        if let WorkerPlacement::Cpu(cpu) = placement
            && !selected.insert(cpu)
        {
            return Err(Error::Config("workers must use distinct CPUs"));
        }
    }
    for result in pool.broadcast(|ctx| placements[ctx.index()].apply()) {
        result?;
    }
    Ok(())
}

impl WorkerPlacement {
    #[cfg(target_os = "linux")]
    /// Logical processors available to the calling thread, in increasing order.
    /// A container's CPU time quota may further restrict the pool's size.
    pub fn allowed_cpus() -> Result<Vec<usize>, Error> {
        // SAFETY: cpu_set_t is an integer bitset. The kernel receives an
        // exclusive, initialized mask of the supplied size for this thread.
        let mut mask: libc::cpu_set_t = unsafe { std::mem::zeroed() };
        // SAFETY: zero means the current thread. The buffer is live and sized
        // as above. A kernel needing a larger mask returns an error.
        if unsafe { libc::sched_getaffinity(0, size_of_val(&mask), &mut mask) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // SAFETY: all indices are strictly inside the initialized CPU set.
        Ok((0..libc::CPU_SETSIZE as usize)
            .filter(|&i| unsafe { libc::CPU_ISSET(i, &mask) })
            .collect())
    }

    #[cfg(target_os = "linux")]
    fn apply(self) -> Result<(), Error> {
        let Self::Cpu(cpu) = self else {
            return Err(Error::Unsupported(
                "thread quality of service requires macOS",
            ));
        };
        if !Self::allowed_cpus()?.contains(&cpu) {
            return Err(Error::Config("CPU outside the worker's inherited mask"));
        }
        // SAFETY: cpu was returned from this thread's bounded mask above.
        // The single-bit mask is fully initialized and lives through the call.
        let result = unsafe {
            let mut mask: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_SET(cpu, &mut mask);
            libc::sched_setaffinity(0, size_of_val(&mask), &mask)
        };
        if result != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        if Self::allowed_cpus()? != [cpu] {
            return Err(Error::State("worker affinity did not take effect".into()));
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn apply(self) -> Result<(), Error> {
        use libc::qos_class_t::{QOS_CLASS_USER_INITIATED, QOS_CLASS_UTILITY};
        let class = match self {
            Self::Cpu(_) => return Err(Error::Unsupported("CPU placement requires Linux")),
            Self::UserInitiated => QOS_CLASS_USER_INITIATED,
            Self::Utility => QOS_CLASS_UTILITY,
        };
        // SAFETY: this newly allocated native worker changes its own QoS
        // using an SDK class and a valid relative priority.
        let result = unsafe { libc::pthread_set_qos_class_self_np(class, 0) };
        if result != 0 {
            return Err(std::io::Error::from_raw_os_error(result).into());
        }
        if current_qos()? != (class as u32, 0) {
            return Err(Error::State("worker QoS did not take effect".into()));
        }
        Ok(())
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    fn apply(self) -> Result<(), Error> {
        Err(Error::Unsupported(
            "worker placement requires Linux or macOS",
        ))
    }
}

#[cfg(target_os = "macos")]
fn current_qos() -> Result<(u32, i32), Error> {
    let mut class = libc::qos_class_t::QOS_CLASS_UNSPECIFIED;
    let mut priority = 0;
    // SAFETY: both out-pointers are valid for the duration of this call and
    // pthread_self refers to the current live worker.
    let result =
        unsafe { libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut priority) };
    if result != 0 {
        return Err(std::io::Error::from_raw_os_error(result).into());
    }
    Ok((class as u32, priority))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests;
