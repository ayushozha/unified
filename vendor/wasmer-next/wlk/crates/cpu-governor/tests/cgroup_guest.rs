//! The governor against a real kernel. Each test needs root, four CPUs without
//! hyper-threads and an empty cgroup v2 tree at `/cg`, so they are ignored by
//! default. `benchmarks/wlk/cpu_governor.py test` runs them in a Linux guest.
#![cfg(target_os = "linux")]

use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};
use wlk_cpu_governor::{
    Discovery, Governor, Plan, Policy, PoolCgroup, Share, format_cpus, parse_cpus, plan,
};

const MIB: u64 = 1 << 20;
const HOG: &str = "GOVERNOR_TEST_HOG_MIB";

fn policy() -> Policy {
    Policy {
        system_cores: 0,
        reserved_cpus: parse_cpus("0-1").unwrap(),
        memory_reserve: 256 * MIB,
        world_memory: (16 * MIB).try_into().unwrap(),
        ..Policy::default()
    }
}

fn group(name: &str) -> PathBuf {
    Path::new("/cg").join(name)
}

fn governor(name: &str, policy: Policy, guard: Option<PathBuf>) -> Governor {
    let pool = PoolCgroup::create(group(name)).unwrap();
    Governor::new(Discovery::default(), policy, pool, guard).unwrap()
}

fn read(path: PathBuf) -> String {
    fs::read_to_string(path).unwrap().trim().to_owned()
}

fn allowed(pid: u32) -> String {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let line = status.lines().find(|l| l.starts_with("Cpus_allowed_list"));
    line.unwrap().split_whitespace().last().unwrap().to_owned()
}

/// A process that is killed when the test ends.
struct Process(Child);

impl Process {
    fn busy() -> Self {
        Self::start(Command::new("sh").args(["-c", "while :; do :; done"]))
    }

    fn start(command: &mut Command) -> Self {
        Self(command.spawn().unwrap())
    }

    /// CPU time used so far, in clock ticks.
    fn cpu_time(&self) -> u64 {
        let stat = fs::read_to_string(format!("/proc/{}/stat", self.0.id())).unwrap();
        let after_name = stat.rsplit_once(") ").unwrap().1;
        let fields = after_name.split(' ').skip(11).take(2);
        fields.map(|n| n.parse::<u64>().unwrap()).sum()
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The kernel freezes a group in the background and reports when it is done.
fn wait_until_frozen(pool: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !read(pool.join("cgroup.events")).contains("frozen 1") {
        assert!(Instant::now() < deadline, "never froze");
        thread::sleep(Duration::from_millis(10));
    }
}

fn tick(governor: &mut Governor, wait_ms: u64) -> Plan {
    thread::sleep(Duration::from_millis(wait_ms));
    governor.tick(Instant::now()).unwrap()
}

#[test]
#[ignore = "needs a Linux guest"]
fn pool_runs_only_on_spare_cpus() {
    let mut governor = governor("spare", policy(), None);
    let mut process = Process::busy();
    governor.pool().add(process.0.id()).unwrap();
    // Frozen until the first plan: it must not run on every CPU meanwhile.
    let pool = group("spare");
    wait_until_frozen(&pool);
    let frozen = process.cpu_time();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(process.cpu_time(), frozen);

    let plan = tick(&mut governor, 0);
    assert_eq!(format_cpus(&plan.cpus), "2-3");
    assert_eq!(allowed(process.0.id()), "2-3");
    thread::sleep(Duration::from_millis(300));
    assert!(process.cpu_time() > frozen);
    assert_eq!(read(pool.join("cpu.weight")), "1");
    assert_eq!(read(pool.join("memory.max")), plan.memory_max.to_string());
    assert_eq!(read(pool.join("memory.high")), plan.memory_high.to_string());
    assert!(process.0.try_wait().unwrap().is_none());

    // Nothing spare any more: stopped, and not let loose on every CPU.
    let everything = Policy {
        reserved_cpus: parse_cpus("0-3").unwrap(),
        ..policy()
    };
    let mut governor = self::governor("spare", everything, None);
    assert_eq!(tick(&mut governor, 0).worlds, 0);
    wait_until_frozen(&pool);
    let stopped = process.cpu_time();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(process.cpu_time(), stopped);
    assert_eq!(allowed(process.0.id()), "2-3");
}

#[test]
#[ignore = "needs a Linux guest"]
fn a_parent_limit_is_respected() {
    let parent = group("slice");
    fs::create_dir(&parent).unwrap();
    fs::write(parent.join("cpuset.cpus"), "1-2").unwrap();
    let mut governor = governor("slice/pool", policy(), None);
    assert_eq!(format_cpus(&tick(&mut governor, 0).cpus), "2");
}

#[test]
#[ignore = "needs a Linux guest"]
fn finds_a_real_interrupt_and_a_real_device_holder() {
    // Stand-ins for the GPU driver: the serial port's interrupt, and the null
    // device under an NVIDIA name.
    let table = fs::read_to_string("/proc/interrupts").unwrap();
    let name = ["uart-pl011", "ttyS0"]
        .into_iter()
        .find(|name| table.contains(name))
        .unwrap();
    let line = table.lines().find(|line| line.contains(name)).unwrap();
    let irq = line.split(':').next().unwrap().trim();
    fs::write(format!("/proc/irq/{irq}/smp_affinity_list"), "3").unwrap();
    let discovery = Discovery {
        irq_drivers: vec![name.into()],
        ..Discovery::default()
    };
    assert_eq!(format_cpus(&discovery.read().unwrap().pinned), "3");

    let mknod = Command::new("mknod")
        .args(["/dev/nvidia0", "c", "1", "3"])
        .status();
    assert!(mknod.unwrap().success());
    let rank = group("rank");
    fs::create_dir(&rank).unwrap();
    fs::write(rank.join("cpuset.cpus"), "1").unwrap();
    let gpu = File::open("/dev/nvidia0").unwrap();
    let process = Process::start(Command::new("sleep").arg("60").stdin(gpu));
    fs::write(rank.join("cgroup.procs"), process.0.id().to_string()).unwrap();
    let topology = discovery.read().unwrap();
    assert_eq!(format_cpus(&topology.pinned), "1,3");
    assert_eq!(topology.unreadable_processes, 0);
    let policy = Policy {
        reserved_cpus: Default::default(),
        ..policy()
    };
    let plan = plan(&topology, &policy, Share::FULL, Share::FULL, 0);
    assert_eq!(format_cpus(&plan.cpus), "0,2");
}

#[test]
#[ignore = "needs a Linux guest"]
fn real_stalls_shrink_the_pool() {
    let train = group("train");
    fs::create_dir(&train).unwrap();
    let mut governor = governor("elastic", policy(), Some(train.clone()));
    assert_eq!(tick(&mut governor, 0).cpus.len(), 2);
    // Six busy threads on four CPUs always leave one waiting.
    let busy: Vec<_> = (0..6).map(|_| Process::busy()).collect();
    for process in &busy {
        fs::write(train.join("cgroup.procs"), process.0.id().to_string()).unwrap();
    }
    tick(&mut governor, 0);
    assert_eq!(tick(&mut governor, 500).cpus.len(), 1);
    drop(busy);
    tick(&mut governor, 500);
    let plans: Vec<_> = (0..10).map(|_| tick(&mut governor, 100)).collect();
    assert_eq!(plans.last().unwrap().cpus.len(), 2);
}

/// Not a check of its own: the process that `memory_is_taken_back` starts.
#[test]
#[ignore = "helper process"]
fn hog() {
    if let Ok(mib) = std::env::var(HOG) {
        let size = mib.parse::<usize>().unwrap() << 20;
        let block = std::hint::black_box(vec![1u8; size]);
        thread::sleep(Duration::from_secs(60));
        drop(block);
    }
}

#[test]
#[ignore = "needs a Linux guest"]
fn memory_is_taken_back_after_a_grace_period() {
    let mut governor = governor("memory", policy(), None);
    tick(&mut governor, 0);
    let mut hog = Process::start(
        Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "hog"])
            .env(HOG, "300"),
    );
    governor.pool().add(hog.0.id()).unwrap();
    let pool = group("memory");
    let held = || read(pool.join("memory.current")).parse::<u64>().unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while held() < 300 * MIB {
        assert!(Instant::now() < deadline, "only {} bytes", held());
        thread::sleep(Duration::from_millis(50));
    }

    // The job now needs all but 100 MiB of what is free with the hog gone.
    let free = Discovery::default().read().unwrap().memory_available + held();
    let tight = Policy {
        memory_reserve: free - 100 * MIB,
        ..policy()
    };
    let mut governor = self::governor("memory", tight, None);
    for _ in 0..3 {
        tick(&mut governor, 100);
        assert!(hog.0.try_wait().unwrap().is_none(), "killed too early");
    }
    tick(&mut governor, 100);
    let deadline = Instant::now() + Duration::from_secs(10);
    while hog.0.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "still holds {} bytes", held());
        thread::sleep(Duration::from_millis(50));
    }
    let events = read(pool.join("memory.events"));
    assert!(events.contains("oom_kill 1"), "{events}");
}

/// Run last: the ARM64 guest cannot bring a CPU back.
#[test]
#[ignore = "needs a Linux guest"]
fn offline_cpu_freezes_until_the_next_look() {
    let mut governor = governor("hotplug", policy(), None);
    let stale = tick(&mut governor, 0);
    assert_eq!(format_cpus(&stale.cpus), "2-3");
    fs::write("/sys/devices/system/cpu/cpu3/online", "0").unwrap();
    let error = governor.pool().apply(&stale, false).unwrap_err();
    assert!(error.to_string().contains("granted 2;"), "{error}");
    let frozen = || read(group("hotplug").join("cgroup.freeze"));
    assert_eq!(frozen(), "1");
    assert_eq!(format_cpus(&tick(&mut governor, 0).cpus), "2");
    assert_eq!(frozen(), "0");
}
