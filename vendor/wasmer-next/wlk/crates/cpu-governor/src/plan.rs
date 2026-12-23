//! Decides what the pool may use. Pure: no clock, no files.

use crate::{Core, CpuSet, Topology};
use std::num::{NonZeroU32, NonZeroU64};

/// Limits are rounded down to this so that every Linux page size stores them
/// unchanged and an unchanged limit is not written again.
const LIMIT_GRANULE: u64 = 64 * 1024;

/// Share of the memory budget at which the kernel starts to slow the pool, so
/// it is throttled well before the hard limit kills a world.
const HIGH_PERCENT: u64 = 90;

#[derive(Clone, Debug)]
pub struct Policy {
    /// Physical cores kept free on each GPU's NUMA node. Pinned cores count.
    pub cores_per_gpu: u32,
    /// Further physical cores kept free for the operating system.
    pub system_cores: u32,
    /// CPUs never given to the pool, like the kubelet's `--reserved-cpus`.
    pub reserved_cpus: CpuSet,
    /// Memory that must stay available to everything outside the pool.
    pub memory_reserve: u64,
    /// CPU one world needs, in thousandths of a hardware thread.
    pub world_millicpus: NonZeroU32,
    pub world_memory: NonZeroU64,
    /// Share of time, in thousandths, that the training job may spend stalled
    /// before the pool gives ground.
    pub max_stall: u32,
}

impl Default for Policy {
    /// Starting points, not measured optima. Tune them on the real node.
    fn default() -> Self {
        Self {
            cores_per_gpu: 2,
            system_cores: 2,
            reserved_cpus: CpuSet::new(),
            memory_reserve: 64 << 30,
            world_millicpus: NonZeroU32::new(1000).expect("nonzero"),
            world_memory: NonZeroU64::new(512 << 20).expect("nonzero"),
            max_stall: 50,
        }
    }
}

/// Part of the spare capacity the pool may use now, in thousandths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Share(u32);

impl Share {
    pub const FULL: Self = Self(1000);
    /// The pool keeps this much even under constant pressure. A training job
    /// often stalls on itself, and that must not stop the worlds for good.
    pub const MIN: Self = Self(125);
    const STEP: u32 = 100;

    /// Halves above `limit`, recovers in small steps below half of it.
    pub(crate) fn update(&mut self, stall: u32, limit: u32) {
        if stall > limit {
            self.0 = (self.0 / 2).max(Self::MIN.0);
        } else if stall <= limit / 2 {
            self.0 = (self.0 + Self::STEP).min(Self::FULL.0);
        }
    }

    fn of(self, amount: u64) -> u64 {
        (u128::from(amount) * u128::from(self.0) / 1000) as u64
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub reserved: CpuSet,
    /// Empty when nothing is spare. The pool must then be stopped, because an
    /// empty `cpuset.cpus` means every CPU to the kernel.
    pub cpus: CpuSet,
    pub memory_high: u64,
    pub memory_max: u64,
    /// Worlds to admit, for `PoolAdmission`. Zero stops the pool.
    pub worlds: u32,
}

/// Splits the machine between the GPUs' needs and the pool.
///
/// `cpu` and `memory` are the shares left after backing off. `pool_memory` is
/// what the pool already holds and could not give back by dropping caches.
pub fn plan(
    topology: &Topology,
    policy: &Policy,
    cpu: Share,
    memory: Share,
    pool_memory: u64,
) -> Plan {
    let named = |core: &Core| {
        [&topology.pinned, &topology.isolated, &policy.reserved_cpus]
            .iter()
            .any(|set| !core.threads.is_disjoint(set))
    };
    // Whole cores: a hyper-thread sibling shares the execution units.
    let (mut reserved, mut spare): (Vec<&Core>, Vec<&Core>) =
        topology.cores.iter().partition(|core| named(core));
    spare.sort_by_key(|core| core.threads.first().copied());

    let gpus_on = |node| {
        topology
            .gpu_nodes
            .iter()
            .filter(|gpu| **gpu == Some(node))
            .count()
    };
    let per_gpu = policy.cores_per_gpu as usize;
    let mut nodes: Vec<u32> = topology.gpu_nodes.iter().copied().flatten().collect();
    nodes.sort_unstable();
    nodes.dedup();
    // Cores for GPUs whose node is unknown or full come from anywhere.
    let mut anywhere = topology
        .gpu_nodes
        .iter()
        .filter(|gpu| gpu.is_none())
        .count()
        * per_gpu;
    for node in nodes {
        let have = reserved.iter().filter(|core| core.node == node).count();
        let need = (gpus_on(node) * per_gpu).saturating_sub(have);
        let taken = take(&mut spare, &mut reserved, need, |core| core.node == node);
        anywhere += need - taken;
    }
    let anywhere = anywhere.saturating_add(policy.system_cores as usize);
    take(&mut spare, &mut reserved, anywhere, |_| true);

    // Backing off drops the last cores first, so put cores beside GPUs last.
    spare.retain(|core| core.threads.is_subset(&topology.allowed));
    spare.sort_by_key(|core| gpus_on(core.node));
    let keep = (cpu.of(spare.len() as u64) as usize).max(1);
    let flat = |cores: &[&Core]| -> CpuSet {
        cores
            .iter()
            .flat_map(|core| &core.threads)
            .copied()
            .collect()
    };
    let cpus = flat(&spare[..keep.min(spare.len())]);

    let budget = topology
        .memory_available
        .saturating_add(pool_memory)
        .min(topology.memory_total)
        .saturating_sub(policy.memory_reserve);
    let granule = |bytes: u64| bytes / LIMIT_GRANULE * LIMIT_GRANULE;
    let memory_max = granule(budget);
    let memory_high = granule(memory.of(budget / 100 * HIGH_PERCENT));

    let by_cpu = cpus.len() as u64 * 1000 / u64::from(policy.world_millicpus.get());
    let by_memory = memory_high / policy.world_memory;
    Plan {
        reserved: flat(&reserved),
        cpus,
        memory_high,
        memory_max,
        worlds: u32::try_from(by_cpu.min(by_memory)).unwrap_or(u32::MAX),
    }
}

/// Moves up to `count` matching cores and returns how many it found.
fn take<'a>(
    from: &mut Vec<&'a Core>,
    to: &mut Vec<&'a Core>,
    count: usize,
    matches: impl Fn(&Core) -> bool,
) -> usize {
    let before = to.len();
    from.retain(|&core| {
        let moved = to.len() - before < count && matches(core);
        if moved {
            to.push(core);
        }
        !moved
    });
    to.len() - before
}
