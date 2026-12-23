//! Load the files back, one batch at a time.
use super::{Digest, Error, Table};
use arrow_array::{
    Array, BinaryArray, BooleanArray, Float64Array, Int32Array, Int64Array, RecordBatch,
    RecordBatchReader, StringArray, UInt64Array,
};
use arrow_ipc::reader::FileReader;
use arrow_schema::SchemaRef;
use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use std::{
    fs::File,
    io::{Read, Seek},
};

const PARQUET_MAGIC: &[u8; 4] = b"PAR1";

/// An observation or action read back from a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Int32(i32),
    Binary(Vec<u8>),
}

/// One row of the trajectory table. Field names follow the columns.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub index: i64,
    pub episode_index: i64,
    pub frame_index: i64,
    pub timestamp: Option<f64>,
    pub observation: Value,
    pub state_digest: Option<Digest>,
    pub action: Value,
    pub reward: f64,
    pub done: bool,
    pub terminated: bool,
    pub truncated: bool,
    /// Set only on the last row of an episode.
    pub next_observation: Option<Value>,
    pub next_state_digest: Option<Digest>,
    pub seed: Option<u64>,
    pub policy_version: Option<String>,
}

/// One row of the tree table.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub tree_index: i64,
    pub node_index: i64,
    pub parent_index: Option<i64>,
    pub depth: i64,
    pub state_digest: Option<Digest>,
    pub episode_index: Option<i64>,
    pub frame_index: Option<i64>,
    pub visits: Option<u64>,
    pub value: Option<f64>,
}

/// An opened file whose table, version and columns have been checked.
/// Iterate it for Arrow batches, or use [`Self::rows`] or [`Self::nodes`].
pub struct Reader {
    table: Table,
    schema: SchemaRef,
    batches: Box<dyn RecordBatchReader>,
}

impl Reader {
    /// The format is taken from the first bytes of the file.
    pub fn open(mut file: File) -> Result<Self, Error> {
        let mut magic = [0; PARQUET_MAGIC.len()];
        file.read_exact(&mut magic)?;
        file.rewind()?;
        let (schema, batches): (_, Box<dyn RecordBatchReader>) = if &magic == PARQUET_MAGIC {
            let builder = ParquetRecordBatchReaderBuilder::try_new(file)?;
            (builder.schema().clone(), Box::new(builder.build()?))
        } else {
            let reader = FileReader::try_new_buffered(file, None)?;
            (reader.schema(), Box::new(reader))
        };
        Ok(Self {
            table: Table::identify(&schema)?,
            schema,
            batches,
        })
    }

    pub fn table(&self) -> Table {
        self.table
    }

    pub fn rows(self) -> Result<impl Iterator<Item = Result<Row, Error>>, Error> {
        self.decode(Table::Trajectory, row)
    }

    pub fn nodes(self) -> Result<impl Iterator<Item = Result<Node, Error>>, Error> {
        self.decode(Table::Tree, node)
    }

    fn decode<T>(
        self,
        table: Table,
        decode: fn(&Cells<'_>) -> Result<T, Error>,
    ) -> Result<impl Iterator<Item = Result<T, Error>>, Error> {
        if self.table != table {
            return Err(Error::Schema(format!("expected a {table:?} table")));
        }
        Ok(self.flat_map(move |batch| {
            let items: Vec<_> = match batch {
                Ok(batch) => (0..batch.num_rows())
                    .map(|row| decode(&Cells { batch: &batch, row }))
                    .collect(),
                Err(error) => vec![Err(error)],
            };
            items
        }))
    }
}

impl Iterator for Reader {
    type Item = Result<RecordBatch, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        // Parquet batches come without the table name and version. Put them back.
        let batch = self.batches.next()?;
        let batch = batch.and_then(|batch| batch.with_schema(self.schema.clone()));
        Some(batch.map_err(Error::from))
    }
}

struct Cells<'a> {
    batch: &'a RecordBatch,
    row: usize,
}

impl<'a> Cells<'a> {
    fn array<A: Array + 'static>(&self, name: &str) -> Result<Option<&'a A>, Error> {
        let array = self
            .batch
            .column_by_name(name)
            .and_then(|column| column.as_any().downcast_ref::<A>())
            .ok_or_else(|| Error::Schema(format!("column {name} has the wrong type")))?;
        Ok(array.is_valid(self.row).then_some(array))
    }

    fn int(&self, name: &str) -> Result<Option<i64>, Error> {
        Ok(self.array::<Int64Array>(name)?.map(|a| a.value(self.row)))
    }

    fn uint(&self, name: &str) -> Result<Option<u64>, Error> {
        Ok(self.array::<UInt64Array>(name)?.map(|a| a.value(self.row)))
    }

    fn float(&self, name: &str) -> Result<Option<f64>, Error> {
        Ok(self.array::<Float64Array>(name)?.map(|a| a.value(self.row)))
    }

    fn flag(&self, name: &str) -> Result<bool, Error> {
        required(self.array::<BooleanArray>(name)?.map(|a| a.value(self.row)))
    }

    fn digest(&self, name: &str) -> Result<Option<Digest>, Error> {
        self.array::<BinaryArray>(name)?
            .map(|a| a.value(self.row).try_into())
            .transpose()
            .map_err(|_| Error::Schema(format!("{name} is not 32 bytes")))
    }

    fn value(&self, name: &str) -> Result<Option<Value>, Error> {
        if let Ok(array) = self.array::<Int32Array>(name) {
            return Ok(array.map(|a| Value::Int32(a.value(self.row))));
        }
        let array = self.array::<BinaryArray>(name)?;
        Ok(array.map(|a| Value::Binary(a.value(self.row).to_vec())))
    }
}

fn required<T>(value: Option<T>) -> Result<T, Error> {
    value.ok_or_else(|| Error::Schema("null in a required column".into()))
}

fn row(cells: &Cells<'_>) -> Result<Row, Error> {
    Ok(Row {
        index: required(cells.int("index")?)?,
        episode_index: required(cells.int("episode_index")?)?,
        frame_index: required(cells.int("frame_index")?)?,
        timestamp: cells.float("timestamp")?,
        observation: required(cells.value("observation.state")?)?,
        state_digest: cells.digest("state_digest")?,
        action: required(cells.value("action")?)?,
        reward: required(cells.float("next.reward")?)?,
        done: cells.flag("next.done")?,
        terminated: cells.flag("next.terminated")?,
        truncated: cells.flag("next.truncated")?,
        next_observation: cells.value("next.observation.state")?,
        next_state_digest: cells.digest("next.state_digest")?,
        seed: cells.uint("seed")?,
        policy_version: cells
            .array::<StringArray>("policy_version")?
            .map(|a| a.value(cells.row).to_owned()),
    })
}

fn node(cells: &Cells<'_>) -> Result<Node, Error> {
    Ok(Node {
        tree_index: required(cells.int("tree_index")?)?,
        node_index: required(cells.int("node_index")?)?,
        parent_index: cells.int("parent_index")?,
        depth: required(cells.int("depth")?)?,
        state_digest: cells.digest("state_digest")?,
        episode_index: cells.int("episode_index")?,
        frame_index: cells.int("frame_index")?,
        visits: cells.uint("visits")?,
        value: cells.float("value")?,
    })
}
