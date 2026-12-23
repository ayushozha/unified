//! One row per branch point, linked to its parent and to the step that led to it.
use super::{
    Digest, Error, Format, GroupLimits,
    table::{Sink, tree_schema},
};
use arrow_array::{
    RecordBatch,
    builder::{BinaryBuilder, Float64Builder, Int64Builder, UInt64Builder},
};
use std::{io::Write, sync::Arc};

/// A node as the code that forked the world describes it.
#[derive(Clone, Copy, Debug, Default)]
pub struct NewNode {
    /// A `node_index` returned earlier by this writer. `None` starts a new tree.
    pub parent: Option<i64>,
    pub state_digest: Option<Digest>,
    /// `episode_index` and `frame_index` of the step that produced this state.
    pub step: Option<(i64, i64)>,
    pub visits: Option<u64>,
    pub value: Option<f64>,
}

struct Columns {
    tree: Int64Builder,
    node: Int64Builder,
    parent: Int64Builder,
    depth: Int64Builder,
    digest: BinaryBuilder,
    episode: Int64Builder,
    frame: Int64Builder,
    visits: UInt64Builder,
    value: Float64Builder,
}

/// Streams nodes to a file, parents first. Keeps 16 bytes for each node written.
pub struct TreeWriter<W: Write + Send> {
    sink: Sink<W>,
    columns: Columns,
    /// Tree and depth of every node, indexed by `node_index`.
    nodes: Vec<(i64, i64)>,
    trees: i64,
}

impl<W: Write + Send> TreeWriter<W> {
    pub fn new(out: W, format: Format, limits: GroupLimits) -> Result<Self, Error> {
        Ok(Self {
            sink: Sink::new(out, format, tree_schema(), limits)?,
            columns: Columns {
                tree: Int64Builder::new(),
                node: Int64Builder::new(),
                parent: Int64Builder::new(),
                depth: Int64Builder::new(),
                digest: BinaryBuilder::new(),
                episode: Int64Builder::new(),
                frame: Int64Builder::new(),
                visits: UInt64Builder::new(),
                value: Float64Builder::new(),
            },
            nodes: Vec::new(),
            trees: 0,
        })
    }

    /// Append a node and return its `node_index`.
    pub fn push(&mut self, node: NewNode) -> Result<i64, Error> {
        self.sink.check()?;
        let (tree, depth) = match node.parent {
            None => (self.trees, 0),
            Some(parent) => {
                let (tree, depth) = usize::try_from(parent)
                    .ok()
                    .and_then(|parent| self.nodes.get(parent))
                    .ok_or(Error::Input("write a parent before its children"))?;
                (*tree, depth + 1)
            }
        };
        let index = self.nodes.len() as i64;
        self.nodes.push((tree, depth));
        self.trees += i64::from(node.parent.is_none());
        let c = &mut self.columns;
        c.tree.append_value(tree);
        c.node.append_value(index);
        c.parent.append_option(node.parent);
        c.depth.append_value(depth);
        c.digest.append_option(node.state_digest);
        c.episode.append_option(node.step.map(|step| step.0));
        c.frame.append_option(node.step.map(|step| step.1));
        c.visits.append_option(node.visits);
        c.value.append_option(node.value);
        if self.sink.count(0) {
            self.write_group()?;
        }
        Ok(index)
    }

    fn write_group(&mut self) -> Result<(), Error> {
        let c = &mut self.columns;
        let batch = RecordBatch::try_new(
            self.sink.schema(),
            vec![
                Arc::new(c.tree.finish()),
                Arc::new(c.node.finish()),
                Arc::new(c.parent.finish()),
                Arc::new(c.depth.finish()),
                Arc::new(c.digest.finish()),
                Arc::new(c.episode.finish()),
                Arc::new(c.frame.finish()),
                Arc::new(c.visits.finish()),
                Arc::new(c.value.finish()),
            ],
        )?;
        self.sink.write(batch)
    }

    /// Write the footer and return the output.
    pub fn finish(mut self) -> Result<W, Error> {
        self.write_group()?;
        self.sink.finish()
    }
}
