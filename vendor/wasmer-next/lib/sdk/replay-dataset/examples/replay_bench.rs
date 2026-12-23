//! Time each recording format on one recorded run. Driven by
//! `benchmarks/wlk/replay_dataset.py`, which starts one process per case:
//! `replay_bench <format> <scalar|binary> <rows> <rounds> <folder>`.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    hint::black_box,
    io::{BufRead, BufReader, BufWriter, Write},
    path::Path,
    time::Instant,
};
use wasmer_replay_dataset::*;
use wasmer_world::{Limits, Program};
use wlk_record::{Event, Recorder};
use wlk_syscalls::TaskId;

type Failure = Box<dyn std::error::Error>;

const GUEST: &[u8] = include_bytes!("../../world/tests/fixtures/episode.wat");
const EPISODE_STEPS: usize = 1_000;
/// Synthetic observation size for the binary case.
const FRAME: usize = 1_024;

#[derive(Serialize, Deserialize)]
struct Line {
    episode: usize,
    observation: String,
    step: StepRecord,
}

struct Run {
    episodes: Vec<EpisodeRecord>,
    /// Noise that does not compress, `FRAME` bytes per step. Empty for scalars.
    frames: Vec<u8>,
}

impl Run {
    /// Step the real guest. The binary case swaps in synthetic observations.
    fn record(rows: usize, binary: bool) -> Result<Self, Failure> {
        let mut world = Program::compile(GUEST, Limits::default())?.create();
        let mut episodes = Vec::new();
        for seed in 0..rows.div_ceil(EPISODE_STEPS) as u64 {
            // Seed 99 traps in this guest by design.
            let seed = 100 + seed;
            let initial = world.reset_episode(seed)?;
            let mut steps = Vec::with_capacity(EPISODE_STEPS);
            for i in 0..EPISODE_STEPS as u64 {
                let action = 4 + ((seed * 31 + i * i) % 13) as i32;
                let step = world.step(action)?;
                steps.push(StepRecord {
                    action,
                    observation: step.observation,
                    reward: step.reward,
                    terminated: step.terminated,
                    truncated: step.truncated,
                });
            }
            episodes.push(EpisodeRecord {
                seed,
                initial,
                steps,
            });
        }
        let size = if binary { rows * FRAME / 8 } else { 0 };
        let mut state = 0u64;
        let frames = (0..size)
            .flat_map(|_| {
                state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let mixed = (state ^ (state >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                (mixed ^ (mixed >> 27)).to_le_bytes()
            })
            .collect();
        Ok(Self { episodes, frames })
    }

    fn frame(&self, episode: usize, step: usize) -> &[u8] {
        &self.frames[(episode * EPISODE_STEPS + step) * FRAME..][..FRAME]
    }

    fn json(&self, path: &Path) -> Result<(), Failure> {
        let mut out = BufWriter::new(File::create(path)?);
        for (e, episode) in self.episodes.iter().enumerate() {
            if self.frames.is_empty() {
                serde_json::to_writer(&mut out, episode)?;
                out.write_all(b"\n")?;
                continue;
            }
            for (i, step) in episode.steps.iter().enumerate() {
                let line = Line {
                    episode: e,
                    observation: STANDARD.encode(self.frame(e, i)),
                    step: *step,
                };
                serde_json::to_writer(&mut out, &line)?;
                out.write_all(b"\n")?;
            }
        }
        Ok(out.flush()?)
    }

    fn tape_limits(&self) -> wlk_record::Limits {
        wlk_record::Limits {
            bytes: 1 << 31,
            events: u32::MAX,
        }
    }

    fn tape(&self, path: &Path) -> Result<(), Failure> {
        let fail = |e| format!("recorder: {e:?}");
        let recorder = Recorder::new(self.tape_limits()).map_err(fail)?;
        for (e, episode) in self.episodes.iter().enumerate() {
            for (i, step) in episode.steps.iter().enumerate() {
                let mut result = [0; 14];
                result[..4].copy_from_slice(&step.observation.to_le_bytes());
                result[4..12].copy_from_slice(&step.reward.to_le_bytes());
                result[12] = step.terminated.into();
                result[13] = step.truncated.into();
                let frame = match self.frames.is_empty() {
                    true => &[][..],
                    false => self.frame(e, i),
                };
                recorder
                    .step(TaskId(1), &step.action.to_le_bytes(), &result, frame)
                    .map_err(fail)?;
            }
        }
        Ok(std::fs::write(path, recorder.export().map_err(fail)?)?)
    }

    fn table(&self, path: &Path, format: Format) -> Result<(), Failure> {
        let binary = !self.frames.is_empty();
        let kinds = Kinds {
            observation: if binary { Kind::Binary } else { Kind::Int32 },
            action: Kind::Int32,
        };
        let file = BufWriter::new(File::create(path)?);
        let mut writer = TrajectoryWriter::new(file, format, kinds, GroupLimits::default())?;
        let state = |observation| State {
            observation,
            digest: None,
        };
        for (e, episode) in self.episodes.iter().enumerate() {
            let initial = match binary {
                true => Bytes::Binary(&[]),
                false => Bytes::Int32(episode.initial),
            };
            writer.begin(Episode {
                seed: Some(episode.seed),
                policy_version: None,
                initial: state(initial),
            })?;
            for (i, step) in episode.steps.iter().enumerate() {
                writer.step(Step {
                    timestamp: None,
                    action: Bytes::Int32(step.action),
                    reward: step.reward,
                    terminated: step.terminated,
                    truncated: step.truncated,
                    next: state(match binary {
                        true => Bytes::Binary(self.frame(e, i)),
                        false => Bytes::Int32(step.observation),
                    }),
                })?;
            }
        }
        writer.finish()?;
        Ok(())
    }
}

/// Decode every row and return the row count and the reward sum.
fn load(format: &str, binary: bool, path: &Path) -> Result<(usize, f64), Failure> {
    let (mut rows, mut sum) = (0, 0.0);
    let mut add = |reward: f64| {
        rows += 1;
        sum += reward;
    };
    match format {
        "jsonl" => {
            for line in BufReader::new(File::open(path)?).lines() {
                let line = line?;
                if binary {
                    let line: Line = serde_json::from_str(&line)?;
                    black_box(STANDARD.decode(&line.observation)?);
                    add(line.step.reward);
                } else {
                    let episode: EpisodeRecord = serde_json::from_str(&line)?;
                    episode.steps.iter().for_each(|step| add(step.reward));
                }
            }
        }
        "tape" => {
            let tape = std::fs::read(path)?;
            let limits = wlk_record::Limits {
                bytes: 1 << 31,
                events: u32::MAX,
            };
            for event in wlk_record::decode(&tape, limits).map_err(|e| format!("{e:?}"))? {
                if let Event::Step { output, .. } = event {
                    add(f64::from_le_bytes(output[4..12].try_into()?));
                }
            }
        }
        _ => {
            for row in Reader::open(File::open(path)?)?.rows()? {
                add(black_box(row?).reward);
            }
        }
    }
    Ok((rows, sum))
}

#[cfg(target_os = "macos")]
/// Physical footprint, RSS and peak footprint.
fn memory() -> Result<[u64; 3], Failure> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v4>::zeroed();
    // SAFETY: Darwin writes one v4 struct into our aligned, exclusive buffer.
    // It is read only after the call reports success.
    let data = unsafe {
        let pid = libc::getpid();
        if libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, usage.as_mut_ptr().cast()) != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        usage.assume_init()
    };
    Ok([
        data.ri_phys_footprint,
        data.ri_resident_size,
        data.ri_lifetime_max_phys_footprint,
    ])
}

#[cfg(not(target_os = "macos"))]
fn memory() -> Result<[u64; 3], Failure> {
    Err("this benchmark reads Darwin memory counters".into())
}

fn main() -> Result<(), Failure> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [format, workload, rows, rounds, folder] = args.as_slice() else {
        return Err("expected <format> <workload> <rows> <rounds> <folder>".into());
    };
    let (rows, rounds): (usize, usize) = (rows.parse()?, rounds.parse()?);
    if rows == 0 || rows % EPISODE_STEPS != 0 {
        return Err("rows must be a positive multiple of the episode length".into());
    }
    let binary = workload == "binary";
    let path = Path::new(folder).join(format!("{workload}.{format}"));

    if format == "convert" {
        // JSON Lines to Parquet, the same job the Python script does with PyArrow.
        let source = Path::new(folder).join("scalar.jsonl");
        let kinds = Kinds {
            observation: Kind::Int32,
            action: Kind::Int32,
        };
        let mut times = Vec::new();
        for _ in 0..=rounds {
            let start = Instant::now();
            let file = BufWriter::new(File::create(&path)?);
            let limits = GroupLimits::default();
            let mut writer = TrajectoryWriter::new(file, Format::Parquet, kinds, limits)?;
            let input = BufReader::new(File::open(&source)?);
            import_episodes(input, Some("policy-7"), &mut writer)?;
            writer.finish()?;
            times.push(start.elapsed().as_nanos() as u64);
        }
        let (decoded, _) = load("parquet", false, &path)?;
        let bytes = std::fs::metadata(&path)?.len();
        let live = memory()?;
        println!(
            r#"WLK_RESULT {{"rows":{decoded},"bytes":{bytes},"write_ns":{:?},"live":{live:?}}}"#,
            &times[1..]
        );
        return Ok(());
    }

    if format == "stream" {
        // Generated rows, so that memory shows the writer and not the source.
        let kinds = Kinds {
            observation: Kind::Binary,
            action: Kind::Int32,
        };
        let file = BufWriter::new(File::create(&path)?);
        let start = memory()?;
        let limits = GroupLimits::default();
        let mut writer = TrajectoryWriter::new(file, Format::Parquet, kinds, limits)?;
        let mut frame = [0u8; FRAME];
        for i in 0..rows {
            let mut state = i as u64;
            for chunk in frame.as_chunks_mut::<8>().0 {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                *chunk = (state ^ (state >> 29)).to_le_bytes();
            }
            let state = State {
                observation: Bytes::Binary(&frame),
                digest: None,
            };
            if i == 0 {
                writer.begin(Episode {
                    seed: None,
                    policy_version: None,
                    initial: state,
                })?;
            }
            writer.step(Step {
                timestamp: None,
                action: Bytes::Int32(i as i32),
                reward: 1.0,
                terminated: false,
                truncated: false,
                next: state,
            })?;
        }
        writer.finish()?;
        let live = memory()?;
        let bytes = std::fs::metadata(&path)?.len();
        println!(
            r#"WLK_RESULT {{"rows":{rows},"bytes":{bytes},"start":{start:?},"live":{live:?}}}"#
        );
        return Ok(());
    }

    let run = Run::record(rows, binary)?;
    let start = memory()?;
    let (mut write, mut read) = (Vec::new(), Vec::new());
    let expected: f64 = run
        .episodes
        .iter()
        .flat_map(|episode| &episode.steps)
        .map(|step| step.reward)
        .sum();
    // The first round warms the caches and is dropped.
    for _ in 0..=rounds {
        let clock = Instant::now();
        match format.as_str() {
            "jsonl" => run.json(&path)?,
            "tape" => run.tape(&path)?,
            "arrow" => run.table(&path, Format::Arrow)?,
            "parquet" => run.table(&path, Format::Parquet)?,
            _ => return Err("unknown format".into()),
        }
        write.push(clock.elapsed().as_nanos() as u64);
        let clock = Instant::now();
        let result = load(format, binary, &path)?;
        read.push(clock.elapsed().as_nanos() as u64);
        if result != (rows, expected) {
            return Err("decoded rows differ from the recorded run".into());
        }
    }
    let live = memory()?;
    let bytes = std::fs::metadata(&path)?.len();
    println!(
        r#"WLK_RESULT {{"rows":{rows},"bytes":{bytes},"write_ns":{:?},"read_ns":{:?},"start":{start:?},"live":{live:?}}}"#,
        &write[1..],
        &read[1..]
    );
    Ok(())
}
