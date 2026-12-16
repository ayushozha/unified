//! Local, metered environment commands. All guest calls use the host SDK.

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::BufReader,
    path::{Path, PathBuf},
    time::Instant,
};
use wasmer_world::{Limits, Program, Step, World};

#[derive(Debug, Parser)]
pub struct WorldCommand {
    /// Maximum memory size in 64 KiB pages.
    #[arg(long, global = true)]
    pages: Option<u32>,
    /// Maximum instructions per guest call.
    #[arg(long, global = true)]
    fuel: Option<u64>,
    #[command(subcommand)]
    operation: Operation,
}

#[derive(Debug, Args)]
struct Input {
    /// Local trusted Wasm or WAT module.
    module: PathBuf,
    /// Start a new episode at this seed (default zero).
    #[arg(long, conflicts_with = "restore")]
    seed: Option<u64>,
    /// Continue a trusted checkpoint saved for this source and configuration.
    #[arg(long)]
    restore: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum Operation {
    /// Create a new checkpoint without replacing an existing file.
    #[command(visible_alias = "create")]
    Snapshot {
        #[command(flatten)]
        input: Input,
        output: PathBuf,
        #[arg(long, allow_negative_numbers = true)]
        action: Vec<i32>,
    },
    /// Execute one transition in a new or restored episode.
    Exec {
        #[command(flatten)]
        input: Input,
        #[arg(long, allow_negative_numbers = true)]
        action: i32,
    },
    /// Validate a checkpoint and show its memory and episode position.
    Inspect {
        module: PathBuf,
        checkpoint: PathBuf,
    },
    /// Time repeated warm rewinds and checked steps from one known state.
    Bench {
        #[command(flatten)]
        input: Input,
        #[arg(long, allow_negative_numbers = true)]
        action: i32,
        #[arg(long, default_value_t = 1000, value_parser = clap::value_parser!(u32).range(1..=1_000_000))]
        iterations: u32,
    },
    /// Compare a JSONL recording against the current guest without network access.
    VerifyParity {
        module: PathBuf,
        episodes: PathBuf,
        #[arg(long)]
        expect_runs: Option<usize>,
    },
}

fn state(world: &World) -> Value {
    let (step, done) = world.episode();
    json!({"pages": world.pages(), "step": step, "done": done})
}

fn transition(s: Step) -> Value {
    json!({"observation": s.observation, "reward": s.reward,
           "terminated": s.terminated, "truncated": s.truncated, "step": s.number})
}

fn bench(mut world: World, action: i32, iterations: u32) -> Result<Value> {
    let base = world.snapshot();
    let expected = world.step(action)?;
    let mut times = Vec::with_capacity(iterations as usize);
    let begin = Instant::now();
    for _ in 0..iterations {
        let start = Instant::now();
        world.rewind(&base)?;
        let next = world.step(action)?;
        times.push(u64::try_from(start.elapsed().as_nanos()).context("step duration overflow")?);
        ensure!(next == expected, "repeated step changed its output");
    }
    let elapsed = begin.elapsed().as_nanos().max(1);
    let hdr = wasmer_latency::nanoseconds(&times).map_err(anyhow::Error::msg)?;
    times.sort_unstable();
    let percentile = |p: u64| times[(p * u64::from(iterations)).div_ceil(10_000) as usize - 1];
    Ok(json!({
        "verified": iterations, "result": transition(expected),
        "latency_hdr": hdr,
        "rewind_step_ns": {
            "p50": percentile(5000), "p95": percentile(9500), "p99": percentile(9900),
            "p99_9": percentile(9990), "p99_99": percentile(9999)
        },
        "steps_per_second": f64::from(iterations) * 1e9 / elapsed as f64
    }))
}

impl WorldCommand {
    pub fn execute(self) -> Result<()> {
        let defaults = Limits::default();
        let limits = Limits {
            pages: self.pages.unwrap_or(defaults.pages),
            fuel: self.fuel.unwrap_or(defaults.fuel),
        };
        let compile = |path: &Path| -> Result<Program> {
            let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
            Ok(Program::compile(bytes, limits)?)
        };
        let start = |input: Input| -> Result<World> {
            let mut world = compile(&input.module)?.create();
            if let Some(path) = input.restore {
                world.restore(path)?;
            } else {
                world.reset_episode(input.seed.unwrap_or_default())?;
            }
            Ok(world)
        };
        let value = match self.operation {
            Operation::Snapshot {
                input,
                output,
                action,
            } => {
                let mut world = start(input)?;
                for a in action {
                    world.step(a)?;
                }
                world.save_new(output)?;
                state(&world)
            }
            Operation::Exec { input, action } => transition(start(input)?.step(action)?),
            Operation::Inspect { module, checkpoint } => {
                let mut world = compile(&module)?.create();
                world.restore(checkpoint)?;
                state(&world)
            }
            Operation::Bench {
                input,
                action,
                iterations,
            } => bench(start(input)?, action, iterations)?,
            Operation::VerifyParity {
                module,
                episodes,
                expect_runs,
            } => {
                let report = compile(&module)?
                    .verify_parity(BufReader::new(File::open(episodes)?), expect_runs)?;
                crate::stdout::print(format_args!("{}\n", report.json()?));
                ensure!(report.failed == 0, "{} episodes differed", report.failed);
                return Ok(());
            }
        };
        crate::stdout::print(format_args!("{value}\n"));
        Ok(())
    }
}
