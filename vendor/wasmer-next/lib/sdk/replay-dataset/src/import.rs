//! Convert recordings made by the existing recorders.
use super::{Bytes, Episode, Error, State, Step, TrajectoryWriter};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read, Write};
use wlk_record::Event;

/// Largest JSON line, the same limit as `wasmer_world::MAX_EPISODE_BYTES`.
pub const MAX_EPISODE_BYTES: u64 = 1 << 20;

/// One line of the episode format that `wasmer-rl verify-parity` reads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EpisodeRecord {
    pub seed: u64,
    pub initial: i32,
    pub steps: Vec<StepRecord>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepRecord {
    pub action: i32,
    pub observation: i32,
    pub reward: f64,
    pub terminated: bool,
    pub truncated: bool,
}

fn scalar(value: i32) -> State<'static> {
    State {
        observation: Bytes::Int32(value),
        digest: None,
    }
}

/// Copy episode JSON Lines into a writer with `Int32` observations and actions.
/// Reads one line at a time and returns the number of episodes. After an
/// error, drop the writer instead of finishing it.
pub fn import_episodes<W: Write + Send>(
    mut input: impl BufRead,
    policy_version: Option<&str>,
    writer: &mut TrajectoryWriter<W>,
) -> Result<usize, Error> {
    let mut line = Vec::new();
    let mut count = 0;
    loop {
        line.clear();
        let limit = MAX_EPISODE_BYTES + 1;
        if input.by_ref().take(limit).read_until(b'\n', &mut line)? == 0 {
            return Ok(count);
        }
        count += 1;
        let invalid = |reason: String| Error::Line {
            line: count,
            reason,
        };
        if line.len() as u64 > MAX_EPISODE_BYTES {
            return Err(invalid("episode exceeds the byte limit".into()));
        }
        let episode: EpisodeRecord =
            serde_json::from_slice(&line).map_err(|e| invalid(e.to_string()))?;
        if episode.steps.is_empty() {
            return Err(invalid("at least one step is required".into()));
        }
        writer.begin(Episode {
            seed: Some(episode.seed),
            policy_version,
            initial: scalar(episode.initial),
        })?;
        for step in episode.steps {
            writer.step(Step {
                timestamp: None,
                action: Bytes::Int32(step.action),
                reward: step.reward,
                terminated: step.terminated,
                truncated: step.truncated,
                next: scalar(step.observation),
            })?;
        }
    }
}

/// Copy the steps of one WLKR tape as one episode and return their number.
/// Step payloads are private to the application, so `decode` turns the
/// recorded `(input, output, delta)` bytes into a transition. Syscall, socket
/// and host-call events are skipped. After an error, drop the writer.
pub fn import_tape<W: Write + Send>(
    tape: &[u8],
    limits: wlk_record::Limits,
    episode: Episode<'_>,
    writer: &mut TrajectoryWriter<W>,
    mut decode: impl for<'a> FnMut(&'a [u8], &'a [u8], &'a [u8]) -> Result<Step<'a>, Error>,
) -> Result<usize, Error> {
    let events = wlk_record::decode(tape, limits).map_err(Error::Tape)?;
    writer.begin(episode)?;
    let mut count = 0;
    for event in events {
        if let Event::Step {
            input,
            output,
            delta,
            ..
        } = event
        {
            writer.step(decode(input, output, delta)?)?;
            count += 1;
        }
    }
    Ok(count)
}
