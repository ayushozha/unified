//! The control loop.

use crate::{Discovery, Plan, Policy, PoolCgroup, Share, invalid, plan, read, topology::field};
use std::{
    io,
    path::{Path, PathBuf},
    time::Instant,
};

/// Ticks a pool above its memory budget is throttled before the kernel may
/// kill part of it. Gives the embedder time to end worlds itself.
const EVICTION_GRACE_TICKS: u32 = 3;

#[derive(Debug)]
pub struct Governor {
    discovery: Discovery,
    policy: Policy,
    pool: PoolCgroup,
    guard: Option<Guard>,
    cpu: Share,
    memory: Share,
    ticks_over_budget: u32,
}

/// Pressure of the training job's own cgroup. The machine-wide figure in
/// `/proc/pressure` also counts the pool waiting for itself.
#[derive(Debug)]
struct Guard {
    path: PathBuf,
    last: Option<(Instant, u64, u64)>,
}

impl Governor {
    /// `guard` is the cgroup of the training job. Without it the pool never
    /// backs off, and only the reserved cores and memory protect the job.
    pub fn new(
        discovery: Discovery,
        policy: Policy,
        pool: PoolCgroup,
        guard: Option<PathBuf>,
    ) -> io::Result<Self> {
        let guard = guard.map(|path| Guard { path, last: None });
        if let Some(guard) = &guard {
            // A wrong path must fail now, not leave the job unprotected.
            guard.totals()?;
        }
        Ok(Self {
            discovery,
            policy,
            pool,
            guard,
            cpu: Share::FULL,
            memory: Share::FULL,
            ticks_over_budget: 0,
        })
    }

    pub fn pool(&self) -> &PoolCgroup {
        &self.pool
    }

    /// Looks at the machine again and enforces a new plan. After an error the
    /// previous limits stay in force, or the pool is frozen. Call it again.
    pub fn tick(&mut self, now: Instant) -> io::Result<Plan> {
        if let Some(guard) = &mut self.guard {
            let (cpu, memory) = guard.stall(now)?;
            self.cpu.update(cpu, self.policy.max_stall);
            self.memory.update(memory, self.policy.max_stall);
        }
        let mut topology = self.discovery.read()?;
        topology.allowed = self.pool.allowed_cpus()?;
        let used = self.pool.memory_used()?;
        let plan = plan(&topology, &self.policy, self.cpu, self.memory, used);
        self.ticks_over_budget = if used > plan.memory_max {
            self.ticks_over_budget.saturating_add(1)
        } else {
            0
        };
        let evict = self.ticks_over_budget > EVICTION_GRACE_TICKS;
        self.pool.apply(&plan, evict)?;
        Ok(plan)
    }
}

impl Guard {
    /// CPU and memory stall since the last call, in thousandths of the time.
    fn stall(&mut self, now: Instant) -> io::Result<(u32, u32)> {
        let (cpu, memory) = match self.totals() {
            // The job ended. A restarted one begins again from zero.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.last = None;
                return Ok((0, 0));
            }
            totals => totals?,
        };
        let Some((then, last_cpu, last_memory)) = self.last.replace((now, cpu, memory)) else {
            return Ok((0, 0));
        };
        let elapsed = now.saturating_duration_since(then).as_micros().max(1);
        let share = |total: u64, last: u64| {
            let stalled = u128::from(total.saturating_sub(last));
            (stalled * 1000 / elapsed).min(1000) as u32
        };
        Ok((share(cpu, last_cpu), share(memory, last_memory)))
    }

    fn totals(&self) -> io::Result<(u64, u64)> {
        Ok((
            stall_total(&self.path.join("cpu.pressure"))?,
            stall_total(&self.path.join("memory.pressure"))?,
        ))
    }
}

/// Microseconds in which at least one task waited. The averages beside it are
/// refreshed only every two seconds.
fn stall_total(path: &Path) -> io::Result<u64> {
    let text = read(path)?;
    field(&text, "some ")
        .and_then(|line| line.rsplit_once("total=")?.1.parse().ok())
        .ok_or_else(|| invalid(format!("{}: no stall total", path.display())))
}
