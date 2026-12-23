#![doc = include_str!("../README.md")]

mod import;
mod read;
mod table;
mod trajectory;
mod tree;

pub use import::{EpisodeRecord, MAX_EPISODE_BYTES, StepRecord, import_episodes, import_tape};
pub use read::{Node, Reader, Row, Value};
pub use table::{Format, GroupLimits, MAX_GROUP_BYTES, MAX_VALUE_BYTES, SCHEMA_VERSION, Table};
pub use trajectory::{Bytes, Episode, Kind, Kinds, State, Step, TrajectoryWriter};
pub use tree::{NewNode, TreeWriter};

/// SHA-256 of a world or snapshot, as the recorder computed it.
pub type Digest = [u8; 32];

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid replay dataset: {0}")]
    Schema(String),
    #[error("invalid input: {0}")]
    Input(&'static str),
    #[error("invalid episode on line {line}: {reason}")]
    Line { line: usize, reason: String },
    #[error("invalid tape: {0:?}")]
    Tape(wlk_record::Error),
    /// An earlier write failed, so rows are missing and no footer may be written.
    #[error("the writer already failed")]
    Failed,
    #[error(transparent)]
    Arrow(#[from] arrow_schema::ArrowError),
    #[error(transparent)]
    Parquet(#[from] parquet::errors::ParquetError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
