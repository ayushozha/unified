use super::{Error, Program, World};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read};

mod frames;

/// Maximum size of a single recorded episode, including its line ending.
pub const MAX_EPISODE_BYTES: u64 = 1 << 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    seed: u64,
    initial: i32,
    steps: Vec<Expected>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    action: i32,
    observation: i32,
    reward: f64,
    terminated: bool,
    truncated: bool,
}

/// One-based record and step positions. Step zero denotes reset.
#[derive(Debug, Serialize)]
pub struct Mismatch {
    pub run: usize,
    pub step: usize,
    pub field: &'static str,
}

/// Summary of complete, independent episodes. Guest values are not logged.
#[derive(Debug, Default, Serialize)]
pub struct ParityReport {
    pub runs: usize,
    pub matched: usize,
    pub failed: usize,
    pub first_mismatch: Option<Mismatch>,
}

impl ParityReport {
    /// Encode the same report for both command-line interfaces.
    pub fn json(&self) -> Result<String, Error> {
        serde_json::to_string(self).map_err(|e| Error::State(e.to_string()))
    }

    fn record(
        &mut self,
        program: &Program,
        seed: u64,
        initial: i32,
        steps: impl IntoIterator<Item = Expected>,
    ) {
        self.runs += 1;
        if let Some(error) = compare(&mut program.create(), self.runs, seed, initial, steps) {
            self.failed += 1;
            self.first_mismatch.get_or_insert(error);
        } else {
            self.matched += 1;
        }
    }

    fn finish(self, expected_runs: Option<usize>) -> Result<Self, Error> {
        if self.runs == 0 || expected_runs.is_some_and(|n| n != self.runs) {
            return Err(Error::Config("empty input or unexpected run count"));
        }
        Ok(self)
    }
}

fn compare(
    world: &mut World,
    run: usize,
    seed: u64,
    initial: i32,
    steps: impl IntoIterator<Item = Expected>,
) -> Option<Mismatch> {
    let mismatch = |step, field| Some(Mismatch { run, step, field });
    match world.reset_episode(seed) {
        Ok(obs) if obs == initial => {}
        Ok(_) => return mismatch(0, "initial"),
        Err(_) => return mismatch(0, "reset"),
    }
    for (i, expected) in steps.into_iter().enumerate() {
        let Ok(actual) = world.step(expected.action) else {
            return mismatch(i + 1, "execution");
        };
        let field = if actual.observation != expected.observation {
            "observation"
        } else if actual.reward != expected.reward {
            "reward"
        } else if actual.terminated != expected.terminated {
            "terminated"
        } else if actual.truncated != expected.truncated {
            "truncated"
        } else {
            continue;
        };
        return mismatch(i + 1, field);
    }
    None
}

impl Program {
    /// Stream bounded JSON lines. A mismatch counts once per episode.
    pub fn verify_parity(
        &self,
        mut input: impl BufRead,
        expected_runs: Option<usize>,
    ) -> Result<ParityReport, Error> {
        let mut report = ParityReport::default();
        let mut buf = Vec::new();
        loop {
            buf.clear();
            if input
                .by_ref()
                .take(MAX_EPISODE_BYTES + 1)
                .read_until(b'\n', &mut buf)?
                == 0
            {
                break;
            }
            let invalid = |reason| Error::Record {
                run: report.runs + 1,
                reason,
            };
            if buf.len() as u64 > MAX_EPISODE_BYTES {
                return Err(invalid("episode exceeds byte limit"));
            }
            let record: Record = serde_json::from_slice(&buf)
                .map_err(|_| invalid("invalid episode JSON or fields"))?;
            if record.steps.is_empty() {
                return Err(invalid("at least one step is required"));
            }
            report.record(self, record.seed, record.initial, record.steps);
        }
        report.finish(expected_runs)
    }
}
