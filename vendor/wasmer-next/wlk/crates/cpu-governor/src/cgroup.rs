//! The pool's cgroup v2 directory.

use crate::{CpuSet, Plan, format_cpus, in_file, invalid, parse_cpus, read, topology::field};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

const CONTROLLERS: [&str; 3] = ["cpuset", "cpu", "memory"];

/// The kernel's minimum. The default for everything else is 100, so a training
/// thread that lands on one of the pool's cores gets nearly all of it.
const POOL_CPU_WEIGHT: &str = "1";

#[derive(Debug)]
pub struct PoolCgroup {
    path: PathBuf,
    parent: PathBuf,
}

impl PoolCgroup {
    /// Creates the group, or takes over one left by an earlier run. A new
    /// group is frozen until the first plan is applied. The parent must be
    /// delegated to us and hold no processes itself.
    pub fn create(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let parent = path
            .parent()
            .filter(|parent| parent.join("cgroup.controllers").is_file())
            .ok_or_else(|| invalid(format!("{}: parent is not cgroup v2", path.display())))?
            .to_owned();
        let control = parent.join("cgroup.subtree_control");
        let enabled = read(&control)?;
        for name in CONTROLLERS {
            if !enabled.split_whitespace().any(|have| have == name) {
                write(&control, &format!("+{name}"))?;
            }
        }
        match fs::create_dir(&path) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                return Err(in_file(&path, error));
            }
            _ => {}
        }
        let pool = Self { path, parent };
        if read(&pool.path.join("cpuset.cpus"))?.trim().is_empty() {
            pool.freeze(true)?;
        }
        Ok(pool)
    }

    /// Moves a process and its future children into the pool.
    pub fn add(&self, pid: u32) -> io::Result<()> {
        write(&self.path.join("cgroup.procs"), &pid.to_string())
    }

    pub(crate) fn allowed_cpus(&self) -> io::Result<CpuSet> {
        parse_cpus(&read(&self.parent.join("cpuset.cpus.effective"))?)
    }

    /// Memory the pool holds, without the file cache that `MemAvailable`
    /// already counts as free.
    pub(crate) fn memory_used(&self) -> io::Result<u64> {
        let path = self.path.join("memory.current");
        let number = |text: &str| {
            text.trim()
                .parse::<u64>()
                .map_err(|_| invalid(format!("{}: not a number: {text:?}", path.display())))
        };
        let mut used = number(&read(&path)?)?;
        let stat = read(&self.path.join("memory.stat"))?;
        for key in ["active_file ", "inactive_file "] {
            used = used.saturating_sub(field(&stat, key).map_or(Ok(0), number)?);
        }
        Ok(used)
    }

    /// Enforces a plan. `evict` allows a `memory.max` below current use, which
    /// makes the kernel kill processes in the pool.
    ///
    /// Leaves the pool frozen if nothing is spare or if the kernel did not
    /// grant exactly the planned CPUs. Freezing finishes in the background,
    /// usually at once; `cgroup.events` says when. Until then the pool stays on
    /// its previous CPUs.
    pub fn apply(&self, plan: &Plan, evict: bool) -> io::Result<()> {
        if plan.worlds == 0 {
            self.freeze(true)?;
        }
        self.set("cpu.weight", POOL_CPU_WEIGHT)?;
        self.set("memory.high", &plan.memory_high.to_string())?;
        if evict || self.memory_used()? <= plan.memory_max {
            self.set("memory.max", &plan.memory_max.to_string())?;
        }
        // Never write an empty set: to the kernel it means every CPU.
        if !plan.cpus.is_empty() {
            let current = parse_cpus(&read(&self.path.join("cpuset.cpus"))?)?;
            if current != plan.cpus {
                write(&self.path.join("cpuset.cpus"), &format_cpus(&plan.cpus))?;
            }
            // An offline or disallowed CPU is accepted above and dropped here.
            let granted = parse_cpus(&read(&self.path.join("cpuset.cpus.effective"))?)?;
            if granted != plan.cpus {
                self.freeze(true)?;
                return Err(invalid(format!(
                    "{}: asked for CPUs {}, kernel granted {}; pool frozen",
                    self.path.display(),
                    format_cpus(&plan.cpus),
                    format_cpus(&granted),
                )));
            }
        }
        if plan.worlds > 0 {
            self.freeze(false)?;
        }
        Ok(())
    }

    fn freeze(&self, frozen: bool) -> io::Result<()> {
        self.set("cgroup.freeze", if frozen { "1" } else { "0" })
    }

    /// Writes only a changed value.
    fn set(&self, file: &str, value: &str) -> io::Result<()> {
        let path = self.path.join(file);
        if read(&path)?.trim() != value {
            write(&path, value)?;
        }
        Ok(())
    }
}

fn write(path: &Path, value: &str) -> io::Result<()> {
    fs::write(path, value).map_err(|error| in_file(path, error))
}
