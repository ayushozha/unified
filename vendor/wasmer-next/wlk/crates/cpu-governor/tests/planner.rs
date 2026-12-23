use std::num::{NonZeroU32, NonZeroU64};
use wlk_cpu_governor::{
    Core, CpuSet, Plan, Policy, Share, Topology, format_cpus, parse_cpus, plan,
};

const GIB: u64 = 1 << 30;

/// SplitMix64, so failures repeat.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % limit
    }

    fn some_of(&mut self, cpus: &CpuSet, one_in: u64) -> CpuSet {
        cpus.iter()
            .copied()
            .filter(|_| self.below(one_in) == 0)
            .collect()
    }
}

/// `threads` hardware threads per core, numbered the way Linux does on x86.
fn machine(nodes: u32, cores: u32, threads: u32, gpus_per_node: u32) -> Topology {
    let total = nodes * cores;
    let cores: Vec<Core> = (0..total)
        .map(|core| Core {
            node: core / cores,
            threads: (0..threads).map(|t| core + t * total).collect(),
        })
        .collect();
    Topology {
        allowed: cores.iter().flat_map(|c| c.threads.clone()).collect(),
        gpu_nodes: (0..nodes * gpus_per_node)
            .map(|gpu| Some(gpu / gpus_per_node))
            .collect(),
        cores,
        memory_total: 2048 * GIB,
        memory_available: 1536 * GIB,
        ..Topology::default()
    }
}

fn full(topology: &Topology, policy: &Policy) -> Plan {
    plan(topology, policy, Share::FULL, Share::FULL, 0)
}

fn cpus(list: &str) -> CpuSet {
    parse_cpus(list).unwrap()
}

#[test]
fn eight_gpu_node_keeps_whole_cores_beside_the_gpus() {
    let mut topology = machine(2, 56, 2, 4);
    topology.pinned = cpus("20,150");
    let plan = full(&topology, &Policy::default());
    // Core 20 (20 and 132) and core 38 (38 and 150) are pinned on node 0. Six
    // more make up 2 x 4 there, node 1 gets 8, and the system gets 2 anywhere.
    assert_eq!(
        format_cpus(&plan.reserved),
        "0-7,20,38,56-63,112-119,132,150,168-175"
    );
    assert_eq!(plan.cpus.len(), 224 - 2 * 18);
    assert_eq!(plan.worlds, 188);
}

#[test]
fn random_machines_never_lose_a_reserved_core_or_byte() {
    let mut random = Random(430);
    let (mut stopped, mut ran) = (0, 0);
    for _ in 0..20_000 {
        let (nodes, cores) = (1 + random.below(4) as u32, 1 + random.below(16) as u32);
        let mut topology = machine(nodes, cores, 1 + random.below(4) as u32, 0);
        // Offline threads leave uneven cores and gaps in the numbering.
        for core in &mut topology.cores {
            for cpu in random.some_of(&core.threads.clone(), 6) {
                if core.threads.len() > 1 {
                    core.threads.remove(&cpu);
                }
            }
        }
        let online: CpuSet = topology
            .cores
            .iter()
            .flat_map(|c| c.threads.clone())
            .collect();
        topology.gpu_nodes = (0..random.below(9))
            .map(|_| Some(random.below(5) as u32).filter(|node| *node < 4))
            .collect();
        topology.pinned = random.some_of(&online, 10);
        topology.isolated = random.some_of(&online, 20);
        topology.allowed = &online - &random.some_of(&online, 15);
        topology.memory_total = random.below(64 * GIB);
        topology.memory_available = random.below(topology.memory_total + 1);
        let policy = Policy {
            cores_per_gpu: random.below(4) as u32,
            system_cores: random.below(4) as u32,
            reserved_cpus: random.some_of(&online, 12),
            memory_reserve: random.below(32 * GIB),
            world_millicpus: NonZeroU32::new(1 + random.below(4000) as u32).unwrap(),
            world_memory: NonZeroU64::new(1 + random.below(4 * GIB)).unwrap(),
            ..Policy::default()
        };
        let used = random.below(8 * GIB);
        let share = [Share::FULL, Share::MIN][random.below(2) as usize];
        let plan = plan(&topology, &policy, share, share, used);

        for named in [&topology.pinned, &topology.isolated, &policy.reserved_cpus] {
            assert!(named.is_subset(&plan.reserved));
        }
        assert!(plan.cpus.is_disjoint(&plan.reserved));
        assert!(plan.cpus.is_subset(&topology.allowed));
        // No physical core is ever split between the two sides.
        for core in &topology.cores {
            for side in [&plan.cpus, &plan.reserved] {
                assert!(core.threads.is_subset(side) || core.threads.is_disjoint(side));
            }
        }
        let kept = |core: &&Core| core.threads.is_subset(&plan.reserved);
        let wanted =
            topology.gpu_nodes.len() * policy.cores_per_gpu as usize + policy.system_cores as usize;
        let reserved = topology.cores.iter().filter(kept).count();
        assert!(reserved >= wanted.min(topology.cores.len()));
        for node in 0..nodes {
            let on_node = |core: &&Core| core.node == node;
            let gpus = topology.gpu_nodes.iter().filter(|g| **g == Some(node));
            let floor = gpus.count() * policy.cores_per_gpu as usize;
            let present = topology.cores.iter().filter(on_node).count();
            let held = topology.cores.iter().filter(on_node).filter(kept).count();
            assert!(held >= floor.min(present));
        }

        assert!(plan.memory_high <= plan.memory_max);
        assert!(plan.memory_max <= topology.memory_total.saturating_sub(policy.memory_reserve));
        let left = topology.memory_available + used;
        assert!(plan.memory_max == 0 || left - plan.memory_max >= policy.memory_reserve);
        let worlds = u64::from(plan.worlds);
        assert!(worlds * policy.world_memory.get() <= plan.memory_high);
        let demand = worlds * u64::from(policy.world_millicpus.get());
        assert!(demand <= plan.cpus.len() as u64 * 1000);
        if plan.worlds == 0 {
            stopped += 1
        } else {
            ran += 1
        }
    }
    // Both outcomes must be exercised for the checks above to mean anything.
    assert!(stopped > 1000 && ran > 1000, "{stopped} stopped, {ran} ran");
}

#[test]
fn nothing_spare_admits_nothing() {
    let mut topology = machine(1, 4, 2, 1);
    topology.pinned = cpus("0-3");
    let plan = full(&topology, &Policy::default());
    assert!(plan.cpus.is_empty());
    assert_eq!(plan.worlds, 0);
    assert_eq!(plan.reserved, cpus("0-7"));
}

#[test]
fn more_cores_wanted_than_exist() {
    let policy = Policy {
        cores_per_gpu: u32::MAX,
        system_cores: u32::MAX,
        ..Policy::default()
    };
    assert_eq!(full(&machine(2, 8, 2, 4), &policy).worlds, 0);
}

#[test]
fn unknown_gpu_node_still_gets_its_cores() {
    let mut topology = machine(2, 8, 1, 0);
    topology.gpu_nodes = vec![None, None];
    let plan = full(&topology, &Policy::default());
    assert_eq!(plan.reserved.len(), 2 * 2 + 2);
}

#[test]
fn backing_off_gives_up_cores_beside_gpus_first() {
    let mut topology = machine(2, 8, 2, 0);
    topology.gpu_nodes = vec![Some(0)];
    let plan = plan(&topology, &Policy::default(), Share::MIN, Share::FULL, 0);
    assert_eq!(plan.cpus, cpus("8,24"), "one whole core, on node 1");
}

#[test]
fn memory_the_pool_holds_is_not_counted_against_it() {
    let policy = Policy {
        memory_reserve: 64 * GIB,
        ..Policy::default()
    };
    let mut topology = machine(1, 64, 1, 0);
    let before = full(&topology, &policy);
    topology.memory_available -= 100 * GIB;
    let after = plan(&topology, &policy, Share::FULL, Share::FULL, 100 * GIB);
    assert_eq!(before.memory_max, after.memory_max);
}

#[test]
fn cpu_lists_round_trip_and_reject_nonsense() {
    for list in ["", "0", "0-3", "0-3,8,10-11", "5,7,9"] {
        assert_eq!(format_cpus(&cpus(list)), list);
    }
    assert_eq!(cpus("0-1\n"), CpuSet::from([0, 1]));
    for bad in ["x", "3-1", "-1", "1-", "0-4294967295", "8192", "1 2"] {
        assert!(parse_cpus(bad).is_err(), "{bad}");
    }
}
