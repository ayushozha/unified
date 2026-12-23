//! SEC-21: cost of rollout receipts on a real seeded environment.
//! Prints one JSON object. Every episode runs once per arm, in rotating order:
//! `plain` is `World` alone, `metered` adds the fuel meter a receipt needs,
//! `recorded` builds the receipt and `signed` also signs it. Samples in
//! `*_step` are episode time divided by its steps. Run through
//! `benchmarks/security/rollout_receipts.py`.
#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("this benchmark reads Darwin memory counters and needs macOS");
}

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    bench::run()
}

#[cfg(target_os = "macos")]
mod bench {
    use serde_json::{Value as Json, json};
    use std::{collections::BTreeMap, fmt::Write, hint::black_box, time::Instant};
    use wasmer_world::receipt::{Receipt, SigningKey, verify, verify_transcript};
    use wasmer_world::{AgentBudget, Limits, Program, Step, World};
    use wlk_rollout_receipt::{Chain, Step as Link};

    type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    const GRID: &str = include_str!("../tests/fixtures/gridworld.wat");
    /// The first private key in RFC 8032 section 7.1. Published, so never use it.
    const TEST_KEY: [u8; 32] = [
        0x9d, 0x61, 0xb1, 0x9d, 0xef, 0xfd, 0x5a, 0x60, 0xba, 0x84, 0x4a, 0xf4, 0x92, 0xec, 0x2c,
        0xc4, 0x44, 0x49, 0xc5, 0x69, 0x7b, 0x32, 0x69, 0x19, 0x70, 0x3b, 0xac, 0x03, 0x1c, 0xae,
        0x7f, 0x60,
    ];
    const ARMS: [&str; 4] = ["plain", "metered", "recorded", "signed"];
    const WARMUP: u64 = 100;
    /// Links timed together, because one is near the clock's resolution.
    const LINKS: u64 = 1000;

    struct Episode {
        seed: u64,
        actions: Vec<i32>,
        observation: i32,
        steps: Vec<(i32, Step)>,
    }

    fn memory() -> [u64; 2] {
        let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
        // SAFETY: Darwin writes into our aligned, exclusive v2 struct. Read only on success.
        let data = unsafe {
            let rc = libc::proc_pid_rusage(
                libc::getpid(),
                libc::RUSAGE_INFO_V2,
                usage.as_mut_ptr().cast(),
            );
            assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
            usage.assume_init()
        };
        [data.ri_phys_footprint, data.ri_resident_size]
    }

    /// Take a random walk until the episode ends.
    fn walk(program: &Program, seed: u64) -> Result<Episode> {
        let mut world = program.create();
        let observation = world.reset_episode(seed)?;
        let mut steps = Vec::new();
        let mut random = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        while !world.episode().1 {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            let action = (random >> 60 & 3) as i32;
            steps.push((action, world.step(action)?));
        }
        Ok(Episode {
            seed,
            actions: steps.iter().map(|(action, _)| *action).collect(),
            observation,
            steps,
        })
    }

    fn plain(mut world: World, episode: &Episode) -> Result {
        world.reset_episode(episode.seed)?;
        for &action in &episode.actions {
            black_box(world.step(action)?);
        }
        Ok(())
    }

    fn recorded(program: &Program, episode: &Episode) -> Result<Receipt> {
        let (mut rollout, _) = program.rollout(episode.seed)?;
        for &action in &episode.actions {
            black_box(rollout.step(action)?);
        }
        Ok(rollout.finish())
    }

    fn summary(samples: &mut [u64]) -> Json {
        samples.sort_unstable();
        let at = |q: f64| samples[((samples.len() - 1) as f64 * q).round() as usize];
        json!({
            "n": samples.len(),
            "p50_ns": at(0.5),
            "p95_ns": at(0.95),
            "p99_ns": at(0.99),
            "mean_ns": samples.iter().sum::<u64>() / samples.len() as u64,
        })
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().fold(String::new(), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
    }

    pub fn run() -> Result {
        let count: u64 = std::env::args().nth(1).ok_or("episodes")?.parse()?;
        let wasm = wat::parse_str(GRID)?;
        let program = Program::compile(&wasm, Limits::default())?;
        let key = SigningKey::from_seed(&TEST_KEY)?;
        let public = key.public_key();
        let episodes = (0..count + WARMUP)
            .map(|seed| walk(&program, seed))
            .collect::<Result<Vec<_>>>()?;
        let start = memory();

        let mut samples: BTreeMap<String, Vec<u64>> = BTreeMap::new();
        let mut totals = [0; ARMS.len()];
        let mut envelopes = Vec::new();
        for (i, episode) in episodes.iter().enumerate() {
            for turn in 0..ARMS.len() {
                let arm = (i + turn) % ARMS.len();
                let timer = Instant::now();
                let envelope = match ARMS[arm] {
                    "plain" => plain(program.create(), episode).map(|()| None)?,
                    "metered" => {
                        let mut world = program.create();
                        world.attach_budget(AgentBudget::new(u64::MAX, u64::MAX))?;
                        plain(world, episode).map(|()| None)?
                    }
                    "recorded" => {
                        black_box(recorded(&program, episode)?);
                        None
                    }
                    _ => Some(recorded(&program, episode)?.sign(&key)),
                };
                let time = timer.elapsed().as_nanos() as u64;
                if i as u64 >= WARMUP {
                    totals[arm] += time;
                    samples
                        .entry(format!("{}_step", ARMS[arm]))
                        .or_default()
                        .push(time / episode.actions.len() as u64);
                }
                envelopes.extend(envelope);
            }
        }
        let live = memory();

        let mut time = |name: &str, i: u64, start: Instant| {
            if i >= WARMUP {
                let spent = start.elapsed().as_nanos() as u64;
                samples.entry(name.into()).or_default().push(spent);
            }
        };
        for (i, (episode, envelope)) in (0..).zip(episodes.iter().zip(&envelopes)) {
            let receipt = verify(envelope, &public)?;
            let timer = Instant::now();
            black_box(receipt.sign(&key));
            time("sign_episode", i, timer);

            let timer = Instant::now();
            black_box(verify(envelope, &public)?);
            time("verify_signature", i, timer);

            let timer = Instant::now();
            verify_transcript(envelope, &public, episode.observation, &episode.steps)?;
            time("verify_transcript", i, timer);

            let timer = Instant::now();
            program.verify_receipt(envelope, &public, episode.seed, &episode.actions)?;
            time("verify_by_rerun", i, timer);

            let mut chain = Chain::start(receipt.environment, 0, &[0; 4]);
            let timer = Instant::now();
            for n in 0..LINKS {
                chain.push(Link {
                    action: &(n as i32).to_le_bytes(),
                    observation: &[0; 4],
                    reward: 0.0,
                    terminated: false,
                    truncated: false,
                })?;
            }
            time("chain_1000_links", i, timer);
            black_box(chain);
        }

        let measured = &episodes[WARMUP as usize..];
        let steps: usize = measured.iter().map(|e| e.actions.len()).sum();
        let throughput: BTreeMap<_, _> = ARMS
            .iter()
            .zip(totals)
            .map(|(arm, ns)| (arm, (steps as f64 * 1e9 / ns as f64).round()))
            .collect();
        let latency: BTreeMap<_, _> = samples
            .iter_mut()
            .map(|(name, times)| (name, summary(times)))
            .collect();
        let longest = episodes
            .iter()
            .zip(&envelopes)
            .max_by_key(|(e, _)| e.actions.len())
            .ok_or("no episodes")?;
        println!(
            "{}",
            json!({
                "episodes": measured.len(),
                "steps": steps,
                "steps_per_second": throughput,
                "latency": latency,
                "envelope_bytes": longest.1.len(),
                "memory": {
                    "before": {"ri_phys_footprint": start[0], "rss": start[1]},
                    "after": {"ri_phys_footprint": live[0], "rss": live[1]},
                },
                "sample": {
                    "wasm": hex(&wasm),
                    "public_key": hex(&public),
                    "envelope": String::from_utf8(longest.1.clone())?,
                    "observation": longest.0.observation,
                    "steps": longest.0.steps.iter().map(|(action, s)| json!([
                        action, s.observation, s.reward, s.terminated, s.truncated,
                    ])).collect::<Vec<_>>(),
                },
            })
        );
        Ok(())
    }
}
