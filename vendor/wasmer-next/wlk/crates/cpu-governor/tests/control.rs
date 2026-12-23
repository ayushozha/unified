//! The control loop over plain files. `cgroup_guest.rs` covers a real kernel.

#![cfg(unix)]

mod common;

use common::{machine, memory, put};
use std::{
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use wlk_cpu_governor::{Discovery, Governor, Plan, Policy, PoolCgroup};

const GIB: u64 = 1 << 30;

struct Node {
    dir: tempfile::TempDir,
    governor: Governor,
    now: Instant,
    stalled: u64,
}

fn policy() -> Policy {
    Policy {
        system_cores: 2,
        memory_reserve: 512 * GIB,
        ..Policy::default()
    }
}

fn pool_file(root: &Path, file: &str) -> String {
    fs::read_to_string(root.join("cg/pool").join(file)).unwrap()
}

fn fake_cgroups(root: &Path) -> PathBuf {
    put(root, "cg/cgroup.controllers", "cpuset cpu io memory\n");
    put(root, "cg/cgroup.subtree_control", "cpuset cpu memory\n");
    put(root, "cg/cpuset.cpus.effective", "0-31\n");
    for (file, text) in [
        ("cgroup.freeze", "0\n"),
        ("cpu.weight", "100\n"),
        ("cpuset.cpus", "\n"),
        ("cpuset.cpus.effective", "0-31\n"),
        ("memory.current", "0\n"),
        ("memory.stat", "anon 0\ninactive_file 0\nactive_file 0\n"),
        ("memory.high", "max\n"),
        ("memory.max", "max\n"),
    ] {
        put(root, &format!("cg/pool/{file}"), text);
    }
    root.join("cg/pool")
}

fn pressure(root: &Path, cpu: u64, memory: u64) {
    for (file, total) in [("cpu", cpu), ("memory", memory)] {
        put(
            root,
            &format!("cg/train/{file}.pressure"),
            &format!(
                "some avg10=0.00 avg60=0.00 avg300=0.00 total={total}\n\
                 full avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"
            ),
        );
    }
}

impl Node {
    /// 16 cores with two threads each; two reserved for the system.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        machine(dir.path(), 1, 16);
        pressure(dir.path(), 0, 0);
        let pool = PoolCgroup::create(fake_cgroups(dir.path())).unwrap();
        let discovery = Discovery {
            root: dir.path().into(),
            ..Discovery::default()
        };
        let guard = Some(dir.path().join("cg/train"));
        Self {
            governor: Governor::new(discovery, policy(), pool, guard).unwrap(),
            dir,
            now: Instant::now(),
            stalled: 0,
        }
    }

    /// Grants whatever is asked, as a kernel with those CPUs online would.
    fn granting() -> Self {
        let node = Self::new();
        let granted = node.dir.path().join("cg/pool/cpuset.cpus.effective");
        fs::remove_file(&granted).unwrap();
        symlink("cpuset.cpus", granted).unwrap();
        node
    }

    /// One second in which the training job stalled for `stall` milliseconds.
    fn tick(&mut self, stall: u64) -> Plan {
        self.stalled += stall * 1000;
        pressure(self.dir.path(), self.stalled, 0);
        self.again()
    }

    fn again(&mut self) -> Plan {
        self.now += Duration::from_secs(1);
        self.governor.tick(self.now).unwrap()
    }
}

#[test]
fn a_new_pool_is_frozen_until_the_cpus_are_confirmed() {
    let mut node = Node::new();
    let root = node.dir.path().to_owned();
    assert_eq!(pool_file(&root, "cgroup.freeze"), "1");
    // The kernel still grants 0-31, which includes reserved cores.
    let error = node.governor.tick(node.now).unwrap_err().to_string();
    assert!(error.contains("kernel granted 0-31"), "{error}");
    assert_eq!(pool_file(&root, "cgroup.freeze"), "1");
    put(&root, "cg/pool/cpuset.cpus.effective", "2-15,18-31\n");
    let plan = node.tick(0);
    assert_eq!(pool_file(&root, "cgroup.freeze"), "0");
    assert_eq!(pool_file(&root, "cpuset.cpus"), "2-15,18-31");
    assert_eq!(pool_file(&root, "cpu.weight"), "1");
    assert_eq!(pool_file(&root, "memory.max"), (1024 * GIB).to_string());
    assert_eq!((plan.cpus.len(), plan.worlds), (28, 28));
}

#[test]
fn stalls_halve_the_pool_and_calm_restores_it() {
    let mut node = Node::granting();
    let mut threads = |stall| node.tick(stall).cpus.len();
    assert_eq!(threads(0), 28);
    assert_eq!(threads(50), 28, "at the limit nothing changes");
    assert_eq!(threads(51), 14);
    assert_eq!(threads(900), 6);
    for _ in 0..5 {
        assert_eq!(threads(900), 2, "one core is always left");
    }
    let recovery: Vec<_> = (0..10).map(|_| threads(25)).collect();
    assert_eq!(recovery, [6, 8, 10, 14, 16, 20, 22, 24, 28, 28]);
}

#[test]
fn memory_stalls_lower_only_the_soft_limit() {
    let mut node = Node::granting();
    let calm = node.tick(0);
    pressure(node.dir.path(), 0, 500_000);
    let plan = node.again();
    assert!(plan.memory_high <= calm.memory_high / 2);
    assert_eq!((plan.memory_max, plan.cpus), (calm.memory_max, calm.cpus));
}

#[test]
fn a_finished_training_job_does_not_hold_the_pool_back() {
    let mut node = Node::granting();
    node.tick(0);
    assert_eq!(node.tick(900).cpus.len(), 14);
    fs::remove_dir_all(node.dir.path().join("cg/train")).unwrap();
    let last = (0..5).map(|_| node.again().cpus.len()).last();
    assert_eq!(last, Some(28));
}

#[test]
fn a_pool_over_budget_is_slowed_before_it_is_killed() {
    let mut node = Node::granting();
    node.tick(0);
    let root = node.dir.path().to_owned();
    let before = pool_file(&root, "memory.max");
    // The pool holds 600 GiB and the training job took nearly all the rest.
    put(&root, "cg/pool/memory.current", &(600 * GIB).to_string());
    memory(&root, 2048 << 20, 100 << 20);
    for _ in 0..3 {
        let plan = node.again();
        assert_eq!(plan.memory_max, 188 * GIB);
        assert_eq!(
            pool_file(&root, "memory.high"),
            plan.memory_high.to_string()
        );
        assert_eq!(pool_file(&root, "memory.max"), before);
    }
    node.again();
    assert_eq!(pool_file(&root, "memory.max"), (188 * GIB).to_string());
}

#[test]
fn page_cache_of_the_pool_is_not_counted_twice() {
    let mut node = Node::granting();
    let before = node.tick(0).memory_max;
    let root = node.dir.path().to_owned();
    put(&root, "cg/pool/memory.current", &(50 * GIB).to_string());
    let stat = format!("anon 0\ninactive_file {}\nactive_file 0\n", 50 * GIB);
    put(&root, "cg/pool/memory.stat", &stat);
    assert_eq!(node.tick(0).memory_max, before);
}

#[test]
fn no_spare_core_freezes_and_never_writes_an_empty_set() {
    let mut node = Node::granting();
    node.tick(0);
    let root = node.dir.path().to_owned();
    put(&root, "sys/devices/system/cpu/isolated", "0-15\n");
    let plan = node.again();
    assert_eq!(plan.worlds, 0);
    assert_eq!(pool_file(&root, "cgroup.freeze"), "1");
    assert_eq!(pool_file(&root, "cpuset.cpus"), "2-15,18-31");
}

#[test]
fn setup_mistakes_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let missing = PoolCgroup::create(dir.path().join("cg/pool")).unwrap_err();
    assert!(missing.to_string().contains("not cgroup v2"), "{missing}");
    let pool = PoolCgroup::create(fake_cgroups(dir.path())).unwrap();
    let typo = Some(dir.path().join("cg/trian"));
    assert!(Governor::new(Discovery::default(), policy(), pool, typo).is_err());
}
