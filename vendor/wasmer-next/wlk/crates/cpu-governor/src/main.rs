//! `wasmer-rolloutd`: prints or enforces the CPU worlds' share of a GPU node.

use std::{
    error::Error,
    path::PathBuf,
    process::ExitCode,
    str::FromStr,
    thread,
    time::{Duration, Instant},
};
use wlk_cpu_governor::{
    Discovery, Governor, Plan, Policy, PoolCgroup, Share, format_cpus, parse_cpus, plan,
};

const USAGE: &str = "\
usage: wasmer-rolloutd plan [options]
       wasmer-rolloutd run --pool CGROUP [--guard CGROUP] [--interval-ms N] [options]

plan prints what the pool would get. run enforces it until stopped and prints a
line of JSON when the CPUs or the number of worlds change. Limits stay in force after it exits.

  --pool CGROUP            cgroup v2 directory for the worlds; made if missing
  --guard CGROUP           the training job's cgroup; back off when it stalls
  --interval-ms N          time between checks (default 1000)
  --cores-per-gpu N        physical cores kept free on each GPU's NUMA node
  --system-cores N         further physical cores kept free
  --reserved-cpus LIST     CPUs never used by the pool, such as 0-3,64-67
  --memory-reserve-mib N   memory kept available outside the pool
  --world-millicpus N      CPU one world needs, in thousandths of a CPU
  --world-memory-mib N     memory one world needs
  --max-stall-permille N   stall of the training job that makes the pool shrink
  --irq-driver NAME        also protect interrupts whose name starts with NAME
  --root DIR               read /sys and /proc below DIR";

const DEFAULT_INTERVAL: Duration = Duration::from_millis(1000);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("wasmer-rolloutd: {error}");
            ExitCode::FAILURE
        }
    }
}

fn number<T: FromStr<Err: Error + 'static>>(value: &str) -> Result<T, Box<dyn Error>> {
    Ok(value.parse()?)
}

fn mib(value: &str) -> Result<u64, Box<dyn Error>> {
    let mib: u64 = value.parse()?;
    Ok(mib.checked_mul(1 << 20).ok_or("memory size too large")?)
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let command = args.next().ok_or(USAGE)?;
    let mut discovery = Discovery::default();
    let mut policy = Policy::default();
    let (mut pool, mut guard) = (None, None);
    let mut interval = DEFAULT_INTERVAL;
    while let Some(option) = args.next() {
        let value = args.next().ok_or_else(|| format!("{option}\n{USAGE}"))?;
        match option.as_str() {
            "--pool" => pool = Some(PathBuf::from(value)),
            "--guard" => guard = Some(PathBuf::from(value)),
            "--interval-ms" => interval = Duration::from_millis(number(&value)?),
            "--cores-per-gpu" => policy.cores_per_gpu = number(&value)?,
            "--system-cores" => policy.system_cores = number(&value)?,
            "--reserved-cpus" => policy.reserved_cpus = parse_cpus(&value)?,
            "--memory-reserve-mib" => policy.memory_reserve = mib(&value)?,
            "--world-millicpus" => policy.world_millicpus = number(&value)?,
            "--world-memory-mib" => policy.world_memory = mib(&value)?.try_into()?,
            "--max-stall-permille" => policy.max_stall = number(&value)?,
            "--irq-driver" => discovery.irq_drivers.push(value),
            "--root" => discovery.root = value.into(),
            _ => return Err(format!("unknown option {option}\n{USAGE}").into()),
        }
    }
    let topology = discovery.read()?;
    eprintln!(
        "gpus={} pinned_cpus={} floating={} unreadable_processes={}",
        topology.gpu_nodes.len(),
        format_cpus(&topology.pinned),
        topology.floating,
        topology.unreadable_processes
    );
    match command.as_str() {
        "plan" => {
            let plan = plan(&topology, &policy, Share::FULL, Share::FULL, 0);
            println!("{}", json(&plan));
            Ok(())
        }
        "run" => {
            let pool = PoolCgroup::create(pool.ok_or("run needs --pool")?)?;
            if guard.is_none() {
                eprintln!("wasmer-rolloutd: no --guard, so the pool will not back off");
            }
            let mut governor = Governor::new(discovery, policy, pool, guard)?;
            let mut last = None;
            loop {
                match governor.tick(Instant::now()) {
                    Ok(plan) => {
                        // The memory budget moves a little on every tick.
                        let now = Some((plan.cpus.clone(), plan.worlds));
                        if last != now {
                            println!("{}", json(&plan));
                            last = now;
                        }
                    }
                    Err(error) => eprintln!("wasmer-rolloutd: {error}"),
                }
                thread::sleep(interval);
            }
        }
        _ => Err(USAGE.into()),
    }
}

fn json(plan: &Plan) -> String {
    format!(
        r#"{{"cpus":"{}","reserved":"{}","memory_high":{},"memory_max":{},"worlds":{}}}"#,
        format_cpus(&plan.cpus),
        format_cpus(&plan.reserved),
        plan.memory_high,
        plan.memory_max,
        plan.worlds
    )
}
