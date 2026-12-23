//! Versioned schemas and the row-group sink shared by both tables.
use super::{Error, Kind, Kinds};
use arrow_array::RecordBatch;
use arrow_ipc::writer::FileWriter;
use arrow_schema::{DataType, Field, Schema, SchemaRef};
use parquet::{
    arrow::ArrowWriter,
    basic::{Compression, ZstdLevel},
    file::properties::WriterProperties,
};
use std::{collections::HashMap, io::Write, sync::Arc};

/// Increase this when a column is added, removed, renamed or changes meaning.
pub const SCHEMA_VERSION: &str = "1";
const TABLE_KEY: &str = "wasmer.replay.table";
const VERSION_KEY: &str = "wasmer.replay.version";

/// Largest single observation or action.
pub const MAX_VALUE_BYTES: usize = 256 << 20;
/// Together with [`MAX_VALUE_BYTES`] this keeps 32-bit Arrow offsets in range.
pub const MAX_GROUP_BYTES: usize = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Table {
    Trajectory,
    Tree,
}

impl Table {
    fn name(self) -> &'static str {
        match self {
            Self::Trajectory => "trajectory",
            Self::Tree => "tree",
        }
    }

    /// Check the name, the version and then every column of an opened file.
    pub(crate) fn identify(schema: &Schema) -> Result<Self, Error> {
        let get = |key| schema.metadata().get(key).map(String::as_str);
        let table = [Self::Trajectory, Self::Tree]
            .into_iter()
            .find(|table| get(TABLE_KEY) == Some(table.name()))
            .ok_or_else(|| Error::Schema("not a replay table".into()))?;
        let version = get(VERSION_KEY).unwrap_or("none");
        if version != SCHEMA_VERSION {
            return Err(Error::Schema(format!(
                "schema version {version}, this reader supports {SCHEMA_VERSION}"
            )));
        }
        let kind = |name| match schema.field_with_name(name).map(Field::data_type) {
            Ok(DataType::Int32) => Kind::Int32,
            _ => Kind::Binary,
        };
        let expected = match table {
            Self::Trajectory => trajectory_schema(Kinds {
                observation: kind(OBSERVATION),
                action: kind(ACTION),
            }),
            Self::Tree => tree_schema(),
        };
        if schema.fields() != expected.fields() {
            return Err(Error::Schema("columns differ from the schema".into()));
        }
        Ok(table)
    }
}

const OBSERVATION: &str = "observation.state";
const ACTION: &str = "action";

fn schema(table: Table, columns: Vec<(&str, DataType, bool)>) -> SchemaRef {
    let fields: Vec<_> = columns
        .into_iter()
        .map(|(name, data, nullable)| Field::new(name, data, nullable))
        .collect();
    let metadata = HashMap::from([
        (TABLE_KEY.to_owned(), table.name().to_owned()),
        (VERSION_KEY.to_owned(), SCHEMA_VERSION.to_owned()),
    ]);
    Arc::new(Schema::new_with_metadata(fields, metadata))
}

pub(crate) fn trajectory_schema(kinds: Kinds) -> SchemaRef {
    use DataType::*;
    let data = |kind| match kind {
        Kind::Int32 => Int32,
        Kind::Binary => Binary,
    };
    schema(
        Table::Trajectory,
        vec![
            ("index", Int64, false),
            ("episode_index", Int64, false),
            ("frame_index", Int64, false),
            ("timestamp", Float64, true),
            (OBSERVATION, data(kinds.observation), false),
            ("state_digest", Binary, true),
            (ACTION, data(kinds.action), false),
            ("next.reward", Float64, false),
            ("next.done", Boolean, false),
            ("next.terminated", Boolean, false),
            ("next.truncated", Boolean, false),
            ("next.observation.state", data(kinds.observation), true),
            ("next.state_digest", Binary, true),
            ("seed", UInt64, true),
            ("policy_version", Utf8, true),
        ],
    )
}

pub(crate) fn tree_schema() -> SchemaRef {
    use DataType::*;
    schema(
        Table::Tree,
        vec![
            ("tree_index", Int64, false),
            ("node_index", Int64, false),
            ("parent_index", Int64, true),
            ("depth", Int64, false),
            ("state_digest", Binary, true),
            ("episode_index", Int64, true),
            ("frame_index", Int64, true),
            ("visits", UInt64, true),
            ("value", Float64, true),
        ],
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// The Arrow IPC file format, uncompressed so that it can be memory mapped.
    Arrow,
    /// Parquet with Zstandard pages.
    Parquet,
}

/// A row group closes at the first limit reached. One group is held in memory.
#[derive(Clone, Copy, Debug)]
pub struct GroupLimits {
    pub rows: usize,
    /// Observation, action and policy version bytes. The row that reaches it is included.
    pub bytes: usize,
}

impl Default for GroupLimits {
    fn default() -> Self {
        Self {
            rows: 1 << 16,
            bytes: 64 << 20,
        }
    }
}

enum Encoder<W: Write + Send> {
    Arrow(FileWriter<W>),
    Parquet(ArrowWriter<W>),
}

pub(crate) struct Sink<W: Write + Send> {
    /// Empty after a failed write. A file with missing rows never gets a footer.
    encoder: Option<Encoder<W>>,
    schema: SchemaRef,
    limits: GroupLimits,
    rows: usize,
    bytes: usize,
}

impl<W: Write + Send> Sink<W> {
    pub fn new(
        out: W,
        format: Format,
        schema: SchemaRef,
        limits: GroupLimits,
    ) -> Result<Self, Error> {
        if limits.rows == 0 || !(1..=MAX_GROUP_BYTES).contains(&limits.bytes) {
            return Err(Error::Input("row group limits are out of range"));
        }
        let encoder = match format {
            Format::Arrow => Encoder::Arrow(FileWriter::try_new(out, &schema)?),
            Format::Parquet => {
                let properties = WriterProperties::builder()
                    .set_compression(Compression::ZSTD(ZstdLevel::default()))
                    .set_max_row_group_row_count(Some(limits.rows))
                    .build();
                Encoder::Parquet(ArrowWriter::try_new(out, schema.clone(), Some(properties))?)
            }
        };
        Ok(Self {
            encoder: Some(encoder),
            schema,
            limits,
            rows: 0,
            bytes: 0,
        })
    }

    pub fn schema(&self) -> SchemaRef {
        self.schema.clone()
    }

    pub fn check(&self) -> Result<(), Error> {
        self.encoder.as_ref().map(|_| ()).ok_or(Error::Failed)
    }

    /// Count one complete row. Returns true when the group must be written.
    pub fn count(&mut self, bytes: usize) -> bool {
        self.rows += 1;
        self.bytes += bytes;
        self.rows >= self.limits.rows || self.bytes >= self.limits.bytes
    }

    /// Write one batch as one record batch or one row group.
    pub fn write(&mut self, batch: RecordBatch) -> Result<(), Error> {
        let mut encoder = self.encoder.take().ok_or(Error::Failed)?;
        (self.rows, self.bytes) = (0, 0);
        if batch.num_rows() > 0 {
            match &mut encoder {
                Encoder::Arrow(file) => file.write(&batch)?,
                Encoder::Parquet(file) => {
                    file.write(&batch)?;
                    file.flush()?;
                }
            }
        }
        self.encoder = Some(encoder);
        Ok(())
    }

    /// Write the footer and return the output.
    pub fn finish(self) -> Result<W, Error> {
        let mut out = match self.encoder.ok_or(Error::Failed)? {
            Encoder::Arrow(mut file) => {
                file.finish()?;
                file.into_inner()?
            }
            Encoder::Parquet(file) => file.into_inner()?,
        };
        out.flush()?;
        Ok(out)
    }
}
