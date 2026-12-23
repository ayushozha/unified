//! One row per step, with the observation that the action was chosen from.
use super::{
    Digest, Error, Format, GroupLimits, MAX_VALUE_BYTES,
    table::{Sink, trajectory_schema},
};
use arrow_array::{
    Array, ArrayRef, RecordBatch,
    builder::{
        BinaryBuilder, BooleanBuilder, Float64Builder, Int32Builder, Int64Builder, StringBuilder,
        UInt64Builder,
    },
};
use std::{io::Write, sync::Arc};

/// Column type of the observations or the actions in one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Int32,
    Binary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kinds {
    pub observation: Kind,
    pub action: Kind,
}

/// A borrowed observation or action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bytes<'a> {
    Int32(i32),
    Binary(&'a [u8]),
}

impl Bytes<'_> {
    fn check(self, kind: Kind) -> Result<(), Error> {
        match (self, kind) {
            (Self::Int32(_), Kind::Int32) => Ok(()),
            (Self::Binary(data), Kind::Binary) if data.len() <= MAX_VALUE_BYTES => Ok(()),
            (Self::Binary(_), Kind::Binary) => Err(Error::Input("observation or action too large")),
            _ => Err(Error::Input("observation or action differs from its kind")),
        }
    }

    fn len(self) -> usize {
        match self {
            Self::Int32(_) => size_of::<i32>(),
            Self::Binary(data) => data.len(),
        }
    }
}

/// What the policy saw, and the world it came from if the recorder hashed it.
#[derive(Clone, Copy, Debug)]
pub struct State<'a> {
    pub observation: Bytes<'a>,
    pub digest: Option<Digest>,
}

#[derive(Clone, Copy, Debug)]
pub struct Episode<'a> {
    pub seed: Option<u64>,
    pub policy_version: Option<&'a str>,
    /// The state returned by reset.
    pub initial: State<'a>,
}

/// One recorded transition, in the order the environment returned it.
#[derive(Clone, Copy, Debug)]
pub struct Step<'a> {
    /// Seconds since the episode began.
    pub timestamp: Option<f64>,
    pub action: Bytes<'a>,
    pub reward: f64,
    pub terminated: bool,
    pub truncated: bool,
    /// The state after the action.
    pub next: State<'a>,
}

enum Column {
    Int32(Int32Builder),
    Binary(BinaryBuilder),
}

impl Column {
    fn new(kind: Kind) -> Self {
        match kind {
            Kind::Int32 => Self::Int32(Int32Builder::new()),
            Kind::Binary => Self::Binary(BinaryBuilder::new()),
        }
    }

    /// Callers check the kind first, so a mismatch is unreachable here.
    fn append(&mut self, value: Option<Bytes<'_>>) {
        match (self, value) {
            (Self::Int32(column), Some(Bytes::Int32(value))) => column.append_value(value),
            (Self::Binary(column), Some(Bytes::Binary(value))) => column.append_value(value),
            (Self::Int32(column), _) => column.append_null(),
            (Self::Binary(column), _) => column.append_null(),
        }
    }

    fn finish(&mut self) -> ArrayRef {
        match self {
            Self::Int32(column) => Arc::new(column.finish()),
            Self::Binary(column) => {
                // Size the next buffer like this one. Growing it again for every group
                // left macOS caching over 1 GiB of freed blocks on a long run.
                let array = column.finish();
                *column = BinaryBuilder::with_capacity(array.len(), array.value_data().len());
                Arc::new(array)
            }
        }
    }
}

struct Columns {
    index: Int64Builder,
    episode: Int64Builder,
    frame: Int64Builder,
    timestamp: Float64Builder,
    observation: Column,
    digest: BinaryBuilder,
    action: Column,
    reward: Float64Builder,
    done: BooleanBuilder,
    terminated: BooleanBuilder,
    truncated: BooleanBuilder,
    next_observation: Column,
    next_digest: BinaryBuilder,
    seed: UInt64Builder,
    policy: StringBuilder,
}

/// The episode being written. `observation` belongs to the next row.
struct Open {
    index: i64,
    frames: i64,
    done: bool,
    seed: Option<u64>,
    policy: Option<String>,
    observation: Owned,
    digest: Option<Digest>,
}

enum Owned {
    Int32(i32),
    Binary(Vec<u8>),
}

impl Owned {
    fn new(value: Bytes<'_>) -> Self {
        match value {
            Bytes::Int32(value) => Self::Int32(value),
            Bytes::Binary(value) => Self::Binary(value.to_vec()),
        }
    }

    /// Replace the value and keep the allocation.
    fn set(&mut self, value: Bytes<'_>) {
        match (self, value) {
            (Self::Binary(buffer), Bytes::Binary(value)) => {
                buffer.clear();
                buffer.extend_from_slice(value);
            }
            (owned, value) => *owned = Self::new(value),
        }
    }

    fn get(&self) -> Bytes<'_> {
        match self {
            Self::Int32(value) => Bytes::Int32(*value),
            Self::Binary(value) => Bytes::Binary(value),
        }
    }
}

/// Streams episodes to a file. Dropping it without [`Self::finish`] leaves a
/// file with no footer, which every reader refuses.
pub struct TrajectoryWriter<W: Write + Send> {
    sink: Sink<W>,
    kinds: Kinds,
    columns: Columns,
    rows: i64,
    episodes: i64,
    open: Option<Open>,
    /// Bytes in the last row, whose `next.*` columns are still missing.
    unfinished: Option<usize>,
}

impl<W: Write + Send> TrajectoryWriter<W> {
    pub fn new(out: W, format: Format, kinds: Kinds, limits: GroupLimits) -> Result<Self, Error> {
        Ok(Self {
            sink: Sink::new(out, format, trajectory_schema(kinds), limits)?,
            kinds,
            columns: Columns {
                index: Int64Builder::new(),
                episode: Int64Builder::new(),
                frame: Int64Builder::new(),
                timestamp: Float64Builder::new(),
                observation: Column::new(kinds.observation),
                digest: BinaryBuilder::new(),
                action: Column::new(kinds.action),
                reward: Float64Builder::new(),
                done: BooleanBuilder::new(),
                terminated: BooleanBuilder::new(),
                truncated: BooleanBuilder::new(),
                next_observation: Column::new(kinds.observation),
                next_digest: BinaryBuilder::new(),
                seed: UInt64Builder::new(),
                policy: StringBuilder::new(),
            },
            rows: 0,
            episodes: 0,
            open: None,
            unfinished: None,
        })
    }

    /// End the current episode and start another. Returns its `episode_index`.
    pub fn begin(&mut self, episode: Episode<'_>) -> Result<i64, Error> {
        self.sink.check()?;
        episode.initial.observation.check(self.kinds.observation)?;
        if episode
            .policy_version
            .is_some_and(|name| name.len() > MAX_VALUE_BYTES)
        {
            return Err(Error::Input("policy version too large"));
        }
        self.end()?;
        let index = self.episodes;
        self.episodes += 1;
        self.open = Some(Open {
            index,
            frames: 0,
            done: false,
            seed: episode.seed,
            policy: episode.policy_version.map(str::to_owned),
            observation: Owned::new(episode.initial.observation),
            digest: episode.initial.digest,
        });
        Ok(index)
    }

    /// Append one transition. Returns its `frame_index`. A rejected step changes nothing.
    pub fn step(&mut self, step: Step<'_>) -> Result<i64, Error> {
        self.sink.check()?;
        match &self.open {
            None => return Err(Error::Input("begin an episode before its first step")),
            Some(open) if open.done => return Err(Error::Input("step after the episode ended")),
            Some(_) => {}
        }
        step.action.check(self.kinds.action)?;
        step.next.observation.check(self.kinds.observation)?;
        self.complete_row(false)?;
        let open = self.open.as_mut().ok_or(Error::Failed)?;
        let observation = open.observation.get();
        let columns = &mut self.columns;
        columns.index.append_value(self.rows);
        columns.episode.append_value(open.index);
        columns.frame.append_value(open.frames);
        columns.timestamp.append_option(step.timestamp);
        columns.observation.append(Some(observation));
        columns.digest.append_option(open.digest);
        columns.action.append(Some(step.action));
        columns.reward.append_value(step.reward);
        columns.done.append_value(step.terminated || step.truncated);
        columns.terminated.append_value(step.terminated);
        columns.truncated.append_value(step.truncated);
        columns.seed.append_option(open.seed);
        columns.policy.append_option(open.policy.as_deref());
        self.unfinished = Some(
            observation.len() + step.action.len() + open.policy.as_ref().map_or(0, String::len),
        );
        let frame = open.frames;
        open.frames += 1;
        open.done = step.terminated || step.truncated;
        open.observation.set(step.next.observation);
        open.digest = step.next.digest;
        self.rows += 1;
        Ok(frame)
    }

    /// Fill the `next.*` columns of the last row once we know whether it ends the episode.
    fn complete_row(&mut self, last: bool) -> Result<(), Error> {
        let Some(mut bytes) = self.unfinished.take() else {
            return Ok(());
        };
        let end = self.open.as_ref().filter(|_| last);
        let observation = end.map(|open| open.observation.get());
        bytes += observation.map_or(0, Bytes::len);
        self.columns.next_observation.append(observation);
        let digest = end.and_then(|open| open.digest);
        self.columns.next_digest.append_option(digest);
        if self.sink.count(bytes) {
            self.write_group()?;
        }
        Ok(())
    }

    fn end(&mut self) -> Result<(), Error> {
        if self.open.as_ref().is_some_and(|open| open.frames == 0) {
            return Err(Error::Input("an episode needs at least one step"));
        }
        self.complete_row(true)?;
        self.open = None;
        Ok(())
    }

    fn write_group(&mut self) -> Result<(), Error> {
        let c = &mut self.columns;
        let arrays: Vec<ArrayRef> = vec![
            Arc::new(c.index.finish()),
            Arc::new(c.episode.finish()),
            Arc::new(c.frame.finish()),
            Arc::new(c.timestamp.finish()),
            c.observation.finish(),
            Arc::new(c.digest.finish()),
            c.action.finish(),
            Arc::new(c.reward.finish()),
            Arc::new(c.done.finish()),
            Arc::new(c.terminated.finish()),
            Arc::new(c.truncated.finish()),
            c.next_observation.finish(),
            Arc::new(c.next_digest.finish()),
            Arc::new(c.seed.finish()),
            Arc::new(c.policy.finish()),
        ];
        let batch = RecordBatch::try_new(self.sink.schema(), arrays)?;
        self.sink.write(batch)
    }

    /// End the last episode, write the footer and return the output.
    pub fn finish(mut self) -> Result<W, Error> {
        self.sink.check()?;
        self.end()?;
        self.write_group()?;
        self.sink.finish()
    }
}
