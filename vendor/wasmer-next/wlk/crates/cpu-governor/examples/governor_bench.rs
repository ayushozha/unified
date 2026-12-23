//! Measurements for ACC-03. `benchmarks/wlk/cpu_governor.py` drives them.
//!
//! `planner` times [`plan`] and runs anywhere. `contend` needs root, four CPUs
//! and cgroup v2 at `/cg`: a "training" workload shares the machine with a pool
//! of busy threads under several kinds of protection.

use std::{
    error::Error,
    hint::black_box,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use wlk_cpu_governor::{
    Core, Discovery, Governor, Policy, PoolCgroup, Share, Topology, parse_cpus, plan,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const RUN: Duration = Duration::from_millis(1500);
const SETTLE: Duration = Duration::from_millis(500);
const TICK: Duration = Duration::from_millis(250);
const TRAIN_CPUS: &str = "0-1";
const TRAIN_THREADS: &str = "2";
const POOL_THREADS: &str = "8";
const PLANS: usize = 20_000;
const WARM_UP: usize = 1_000;
const TICKS: usize = 300;
const IDLE_PROCESSES: usize = 1_000;

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["planner"] => {
            println!("{}", planner());
            Ok(())
        }
        ["contend", rounds] => contend(rounds.parse()?),
        ["ticks"] => ticks(),
        ["burn", group, threads] => burn(group, threads.parse()?),
        ["wake", group] => wake(group),
        _ => Err("usage: governor_bench planner | contend ROUNDS | ticks".into()),
    }
}

fn planner() -> String {
    // Two sockets of 56 cores with two threads each, and eight GPUs.
    let cores: Vec<_> = (0..112)
        .map(|core| Core {
            node: core / 56,
            threads: [core, core + 112].into(),
        })
        .collect();
    let topology = Topology {
        allowed: (0..224).collect(),
        gpu_nodes: (0..8).map(|gpu| Some(gpu / 4)).collect(),
        pinned: (0..8).map(|gpu| gpu * 14).collect(),
        cores,
        memory_total: 2 << 40,
        memory_available: 3 << 39,
        ..Topology::default()
    };
    let policy = Policy::default();
    let mut times = Vec::with_capacity(PLANS);
    for i in 0..PLANS + WARM_UP {
        let start = Instant::now();
        let plan = plan(
            black_box(&topology),
            &policy,
            Share::FULL,
            Share::FULL,
            black_box(0),
        );
        let time = start.elapsed();
        black_box(plan);
        if i >= WARM_UP {
            times.push(time.as_nanos() as u64);
        }
    }
    summary(times)
}

fn summary(mut nanos: Vec<u64>) -> String {
    nanos.sort_unstable();
    let at = |percent: usize| nanos[(nanos.len() * percent).div_ceil(100).max(1) - 1];
    let mean = nanos.iter().sum::<u64>() as f64 / nanos.len() as f64;
    format!(
        r#"{{"n":{},"p50_ns":{},"p95_ns":{},"p99_ns":{},"mean_ns":{mean:.1}}}"#,
        nanos.len(),
        at(50),
        at(95),
        at(99)
    )
}

fn policy() -> Result<Policy> {
    Ok(Policy {
        system_cores: 0,
        reserved_cpus: parse_cpus(TRAIN_CPUS)?,
        memory_reserve: 256 << 20,
        world_memory: (16 << 20).try_into()?,
        ..Policy::default()
    })
}

fn governor(pool: &str) -> Result<Governor> {
    std::fs::create_dir_all("/cg/train")?;
    let pool = PoolCgroup::create(pool)?;
    let guard = Some("/cg/train".into());
    Ok(Governor::new(Discovery::default(), policy()?, pool, guard)?)
}

fn contend(rounds: usize) -> Result<()> {
    let mut governor = governor("/cg/pool")?;
    std::fs::create_dir_all("/cg/light")?;
    std::fs::write("/cg/light/cpu.weight", "1")?;
    let guards = ["alone", "none", "nice19", "weight1", "governor"];
    for round in 0..rounds {
        for step in 0..guards.len() {
            // Rotate so that a burst of host load does not hit one case.
            let guard = guards[(round + step) % guards.len()];
            for work in ["pinned", "floating", "wake"] {
                case(round, guard, work, &mut governor)?;
            }
        }
    }
    Ok(())
}

/// Runs one training workload beside the pool and prints one line of JSON.
///
/// Without protection, and with `nice`, both sides share the root group as two
/// ordinary services would. Priorities do not act across groups.
fn case(round: usize, guard: &str, work: &str, governor: &mut Governor) -> Result<()> {
    let (train, group) = match guard {
        "governor" => ("/cg/train", "/cg/pool"),
        "weight1" => ("/cg/train", "/cg/light"),
        _ => ("/cg", "/cg"),
    };
    let this = std::env::current_exe()?;
    let this = this.to_str().ok_or("path is not UTF-8")?;
    let burn = [this, "burn", group, POOL_THREADS];
    // The guest has `renice` but no `nice`. Threads inherit the shell's value.
    let nice = ["sh", "-c", "renice -n 19 -p $$ >&2 && exec \"$@\"", "sh"];
    let pool = match guard {
        "alone" => None,
        "nice19" => Some(start(&[&nice[..], &burn[..]].concat())?),
        _ => Some(start(&burn)?),
    };
    settle(SETTLE, guard, governor)?;
    let pin = ["taskset", "-c", TRAIN_CPUS];
    let train = match work {
        "pinned" => start(&[&pin[..], &[this, "burn", train, TRAIN_THREADS]].concat())?,
        "floating" => start(&[this, "burn", train, TRAIN_THREADS])?,
        _ => start(&[&pin[..], &[this, "wake", train]].concat())?,
    };
    settle(RUN, guard, governor)?;
    let train = finish(train)?;
    let pool = pool.map_or(Ok("0".into()), finish)?;
    println!(
        r#"CASE {{"round":{round},"guard":"{guard}","work":"{work}","train":{train},"pool":{pool}}}"#
    );
    Ok(())
}

fn settle(time: Duration, guard: &str, governor: &mut Governor) -> Result<()> {
    let end = Instant::now() + time;
    while Instant::now() < end {
        if guard == "governor" {
            governor.tick(Instant::now())?;
        }
        thread::sleep(TICK.min(end.saturating_duration_since(Instant::now())));
    }
    Ok(())
}

fn start(command: &[&str]) -> Result<Child> {
    Ok(Command::new(command[0])
        .args(&command[1..])
        .stdout(Stdio::piped())
        .spawn()?)
}

fn finish(child: Child) -> Result<String> {
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err("workload failed".into());
    }
    Ok(String::from_utf8(output.stdout)?.trim().into())
}

fn join(group: &str) -> Result<()> {
    let procs = Path::new(group).join("cgroup.procs");
    Ok(std::fs::write(procs, std::process::id().to_string())?)
}

/// Prints rounds of fixed work per second over all threads. The pool runs for
/// the settling time as well, so it covers the whole training run.
fn burn(group: &str, threads: usize) -> Result<()> {
    join(group)?;
    let time = if threads.to_string() == POOL_THREADS {
        SETTLE + RUN
    } else {
        RUN
    };
    let start = Instant::now();
    let workers: Vec<_> = (0..threads)
        .map(|_| {
            thread::spawn(move || {
                let mut rounds = 0u64;
                while start.elapsed() < time {
                    let mut x = black_box(rounds | 1);
                    for _ in 0..10_000 {
                        x = black_box(x.wrapping_mul(0x5851_f42d_4c95_7f2d) ^ (x >> 7));
                    }
                    rounds += 1;
                }
                rounds
            })
        })
        .collect();
    let mut rounds = 0;
    for worker in workers {
        rounds += worker.join().map_err(|_| "worker panicked")?;
    }
    println!("{:.1}", rounds as f64 / start.elapsed().as_secs_f64());
    Ok(())
}

/// Prints how late a thread wakes from a 1 ms sleep, like a proxy thread that
/// polls a network card.
fn wake(group: &str) -> Result<()> {
    join(group)?;
    let nap = Duration::from_millis(1);
    let begin = Instant::now();
    let mut late = Vec::new();
    while begin.elapsed() < RUN {
        let start = Instant::now();
        thread::sleep(nap);
        late.push((start.elapsed().saturating_sub(nap)).as_nanos() as u64);
    }
    println!("{late:?}");
    Ok(())
}

/// Times a whole tick, first on a quiet guest and then with many processes.
fn ticks() -> Result<()> {
    let mut governor = governor("/cg/ticks")?;
    let mut measure = |name: &str| -> Result<()> {
        let mut times = Vec::with_capacity(TICKS);
        for _ in 0..TICKS {
            let start = Instant::now();
            governor.tick(start)?;
            times.push(start.elapsed().as_nanos() as u64);
        }
        println!(r#"TICKS {{"case":"{name}","time":{}}}"#, summary(times));
        Ok(())
    };
    measure("quiet")?;
    let mut idle = Vec::new();
    for _ in 0..IDLE_PROCESSES {
        idle.push(Command::new("sleep").arg("600").spawn()?);
    }
    measure("1000_more_processes")?;
    for mut process in idle {
        process.kill()?;
        process.wait()?;
    }
    let status = std::fs::read_to_string("/proc/self/status")?;
    for line in status.lines().filter(|line| line.starts_with("VmHWM")) {
        println!("GOVERNOR_{line}");
    }
    Ok(())
}
