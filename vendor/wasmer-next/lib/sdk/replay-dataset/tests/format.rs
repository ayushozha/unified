//! Limits, versions, empty files, long episodes and damaged files.
use arrow_array::RecordBatch;
use arrow_ipc::writer::FileWriter;
use arrow_schema::Schema;
use parquet::{
    arrow::{ArrowWriter, arrow_reader::ParquetRecordBatchReaderBuilder},
    file::reader::{FileReader as _, SerializedFileReader},
};
use std::{
    fs::File,
    io::{self, Seek, Write},
    sync::Arc,
};
use wasmer_replay_dataset::*;

const FORMATS: [Format; 2] = [Format::Arrow, Format::Parquet];
const SCALAR: Kinds = Kinds {
    observation: Kind::Int32,
    action: Kind::Int32,
};
const BINARY: Kinds = Kinds {
    observation: Kind::Binary,
    action: Kind::Int32,
};

fn state(observation: Bytes<'_>) -> State<'_> {
    State {
        observation,
        digest: None,
    }
}

fn episode(observation: Bytes<'_>) -> Episode<'_> {
    Episode {
        seed: Some(u64::MAX),
        policy_version: None,
        initial: state(observation),
    }
}

fn step(action: i32, observation: Bytes<'_>) -> Step<'_> {
    Step {
        timestamp: None,
        action: Bytes::Int32(action),
        reward: f64::from(action) / 3.0,
        terminated: false,
        truncated: false,
        next: state(observation),
    }
}

fn reopen(mut file: File) -> Result<Reader, Error> {
    file.rewind().unwrap();
    Reader::open(file)
}

fn groups(file: &File) -> Vec<i64> {
    let file = SerializedFileReader::new(file.try_clone().unwrap()).unwrap();
    let groups = file.metadata().row_groups();
    groups.iter().map(|group| group.num_rows()).collect()
}

#[test]
fn an_empty_run_is_a_valid_file_with_the_full_schema() {
    for format in FORMATS {
        let out = tempfile::tempfile().unwrap();
        let mut writer =
            TrajectoryWriter::new(out, format, SCALAR, GroupLimits::default()).unwrap();
        assert_eq!(import_episodes(io::empty(), None, &mut writer).unwrap(), 0);
        let reader = reopen(writer.finish().unwrap()).unwrap();
        assert_eq!(reader.table(), Table::Trajectory);
        assert_eq!(reader.rows().unwrap().count(), 0);

        let out = tempfile::tempfile().unwrap();
        let writer = TreeWriter::new(out, format, GroupLimits::default()).unwrap();
        let reader = reopen(writer.finish().unwrap()).unwrap();
        assert_eq!(reader.table(), Table::Tree);
        assert_eq!(reader.nodes().unwrap().count(), 0);
    }
}

#[test]
fn a_long_episode_crosses_row_groups_without_a_gap() {
    const STEPS: i32 = 200_000;
    let limits = GroupLimits {
        rows: 30_000,
        ..GroupLimits::default()
    };
    for format in FORMATS {
        let out = tempfile::tempfile().unwrap();
        let mut writer = TrajectoryWriter::new(out, format, SCALAR, limits).unwrap();
        writer.begin(episode(Bytes::Int32(0))).unwrap();
        for i in 0..STEPS {
            assert_eq!(
                writer.step(step(i, Bytes::Int32(i + 1))).unwrap(),
                i64::from(i)
            );
        }
        let file = writer.finish().unwrap();
        if format == Format::Parquet {
            let mut want = vec![30_000; 6];
            want.push(20_000);
            assert_eq!(groups(&file), want);
        }
        let mut count = 0;
        for row in reopen(file).unwrap().rows().unwrap() {
            let row = row.unwrap();
            assert_eq!(
                (row.index, row.episode_index, row.frame_index),
                (i64::from(count), 0, i64::from(count))
            );
            assert_eq!(row.observation, Value::Int32(count));
            assert_eq!(row.action, Value::Int32(count));
            assert_eq!(row.reward.to_bits(), (f64::from(count) / 3.0).to_bits());
            assert_eq!(row.seed, Some(u64::MAX));
            let last = (count + 1 == STEPS).then_some(Value::Int32(STEPS));
            assert_eq!(row.next_observation, last);
            count += 1;
        }
        assert_eq!(count, STEPS);
    }
}

#[test]
fn large_observations_close_a_group_by_bytes() {
    let limits = GroupLimits {
        rows: 1_000,
        bytes: 10_000,
    };
    let frame = |i: i32| vec![i as u8; 4_000];
    for format in FORMATS {
        let out = tempfile::tempfile().unwrap();
        let mut writer = TrajectoryWriter::new(out, format, BINARY, limits).unwrap();
        writer.begin(episode(Bytes::Binary(&frame(0)))).unwrap();
        for i in 0..9 {
            writer.step(step(i, Bytes::Binary(&frame(i + 1)))).unwrap();
        }
        let file = writer.finish().unwrap();
        if format == Format::Parquet {
            assert_eq!(groups(&file), [3, 3, 3]);
        }
        let rows: Vec<Row> = reopen(file)
            .unwrap()
            .rows()
            .unwrap()
            .map(Result::unwrap)
            .collect();
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row.observation, Value::Binary(frame(i as i32)));
        }
        assert_eq!(rows[8].next_observation, Some(Value::Binary(frame(9))));
    }
}

/// Write one valid table again with a changed schema.
fn with_schema(format: Format, change: impl Fn(Schema) -> Schema) -> File {
    let out = tempfile::tempfile().unwrap();
    let mut writer = TrajectoryWriter::new(out, format, SCALAR, GroupLimits::default()).unwrap();
    writer.begin(episode(Bytes::Int32(0))).unwrap();
    writer.step(step(1, Bytes::Int32(1))).unwrap();
    let batch = reopen(writer.finish().unwrap())
        .unwrap()
        .next()
        .unwrap()
        .unwrap();
    let schema = Arc::new(change(batch.schema().as_ref().clone()));
    let columns = batch.columns()[..schema.fields().len()].to_vec();
    let batch = RecordBatch::try_new(schema.clone(), columns).unwrap();
    let mut out = tempfile::tempfile().unwrap();
    match format {
        Format::Arrow => {
            let mut writer = FileWriter::try_new(&mut out, &schema).unwrap();
            writer.write(&batch).unwrap();
            writer.finish().unwrap();
        }
        Format::Parquet => {
            let mut writer = ArrowWriter::try_new(&mut out, schema, None).unwrap();
            writer.write(&batch).unwrap();
            writer.close().unwrap();
        }
    }
    out
}

#[test]
fn other_versions_tables_and_columns_are_refused() {
    let message = |file| match reopen(file) {
        Err(Error::Schema(message)) => message,
        Err(other) => panic!("unexpected error {other}"),
        Ok(_) => panic!("the file was accepted"),
    };
    for format in FORMATS {
        assert!(reopen(with_schema(format, |schema| schema)).is_ok());
        let newer = with_schema(format, |mut schema| {
            let old = schema.metadata.insert("wasmer.replay.version", "2");
            assert_eq!(old.as_deref(), Some(SCHEMA_VERSION));
            schema
        });
        assert!(message(newer).contains("version 2"));
        let plain = with_schema(format, |schema| {
            schema.with_metadata(arrow_schema::Metadata::default())
        });
        assert!(message(plain).contains("not a replay table"));
        let short = with_schema(format, |schema| {
            let fields = schema.fields()[..14].to_vec();
            Schema::new_with_metadata(fields, schema.metadata)
        });
        assert!(message(short).contains("columns differ"));
        let steps = reopen(with_schema(format, |schema| schema)).unwrap();
        assert!(matches!(steps.nodes().map(|_| ()), Err(Error::Schema(_))));
    }
}

#[test]
fn metadata_is_visible_to_a_plain_parquet_reader() {
    let file = with_schema(Format::Parquet, |schema| schema);
    let reader = ParquetRecordBatchReaderBuilder::try_new(file).unwrap();
    let metadata = reader.schema().metadata();
    assert_eq!(metadata["wasmer.replay.table"], "trajectory");
    assert_eq!(metadata["wasmer.replay.version"], SCHEMA_VERSION);
}

#[test]
fn an_unfinished_or_cut_file_is_refused() {
    for format in FORMATS {
        let out = tempfile::tempfile().unwrap();
        let copy = out.try_clone().unwrap();
        let limits = GroupLimits {
            rows: 1,
            ..GroupLimits::default()
        };
        let mut writer = TrajectoryWriter::new(out, format, SCALAR, limits).unwrap();
        writer.begin(episode(Bytes::Int32(0))).unwrap();
        for i in 0..5 {
            writer.step(step(i, Bytes::Int32(i))).unwrap();
        }
        drop(writer);
        assert!(reopen(copy).is_err());

        let file = with_schema(format, |schema| schema);
        file.set_len(file.metadata().unwrap().len() - 5).unwrap();
        assert!(reopen(file).is_err());
    }
}

/// Fails once its space is used up, then would accept writes again.
struct Full(usize);

impl Write for Full {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.0 < data.len() {
            self.0 = usize::MAX;
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.0 -= data.len();
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_failed_write_never_produces_a_footer() {
    let limits = GroupLimits {
        rows: 10,
        ..GroupLimits::default()
    };
    // Large rows, so that both encoders reach the output on every group.
    let frame: Vec<u8> = (0..40_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect();
    for format in FORMATS {
        let mut writer = TrajectoryWriter::new(Full(100_000), format, BINARY, limits).unwrap();
        writer.begin(episode(Bytes::Binary(&frame))).unwrap();
        let failed = (0..1_000).any(|i| writer.step(step(i, Bytes::Binary(&frame))).is_err());
        assert!(failed);
        assert!(matches!(
            writer.step(step(0, Bytes::Binary(&frame))),
            Err(Error::Failed)
        ));
        assert!(matches!(writer.finish(), Err(Error::Failed)));
    }
}

#[test]
fn invalid_steps_change_nothing() {
    let out = tempfile::tempfile().unwrap();
    let limits = GroupLimits::default();
    let mut writer = TrajectoryWriter::new(out, Format::Parquet, SCALAR, limits).unwrap();
    assert!(writer.step(step(1, Bytes::Int32(1))).is_err());
    writer.begin(episode(Bytes::Int32(7))).unwrap();
    assert!(
        writer.begin(episode(Bytes::Int32(8))).is_err(),
        "no steps yet"
    );
    assert!(writer.step(step(1, Bytes::Binary(b"x"))).is_err());
    let mut end = step(1, Bytes::Int32(9));
    end.truncated = true;
    writer.step(end).unwrap();
    assert!(
        writer.step(step(1, Bytes::Int32(1))).is_err(),
        "already ended"
    );
    let rows: Vec<Row> = reopen(writer.finish().unwrap())
        .unwrap()
        .rows()
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].observation, Value::Int32(7));
    assert_eq!(rows[0].next_observation, Some(Value::Int32(9)));
    assert!(rows[0].done && rows[0].truncated && !rows[0].terminated);

    let no_rows = GroupLimits { rows: 0, bytes: 1 };
    let too_big = GroupLimits {
        rows: 1,
        bytes: MAX_GROUP_BYTES + 1,
    };
    for limits in [no_rows, too_big] {
        assert!(TreeWriter::new(io::sink(), Format::Arrow, limits).is_err());
    }
}

#[test]
fn tree_parents_must_exist_and_trees_stay_separate() {
    let out = tempfile::tempfile().unwrap();
    let mut tree = TreeWriter::new(out, Format::Parquet, GroupLimits::default()).unwrap();
    let child = |parent| NewNode {
        parent: Some(parent),
        ..NewNode::default()
    };
    assert!(tree.push(child(0)).is_err(), "a node cannot be its parent");
    let a = tree.push(NewNode::default()).unwrap();
    let b = tree.push(NewNode::default()).unwrap();
    let c = tree.push(child(a)).unwrap();
    let d = tree.push(child(b)).unwrap();
    let e = tree.push(child(c)).unwrap();
    for missing in [-1, 5, i64::MAX] {
        assert!(tree.push(child(missing)).is_err());
    }
    let nodes: Vec<_> = reopen(tree.finish().unwrap())
        .unwrap()
        .nodes()
        .unwrap()
        .map(Result::unwrap)
        .map(|n| (n.tree_index, n.node_index, n.parent_index, n.depth))
        .collect();
    let want = [
        (0, a, None, 0),
        (1, b, None, 0),
        (0, c, Some(a), 1),
        (1, d, Some(b), 1),
        (0, e, Some(c), 2),
    ];
    assert_eq!(nodes, want);
}

#[test]
fn bad_json_lines_name_their_line() {
    let good = r#"{"seed":1,"initial":1,"steps":[{"action":1,"observation":2,"reward":1.0,"terminated":false,"truncated":false}]}"#;
    let long = format!("{good}\n{}\n", " ".repeat(MAX_EPISODE_BYTES as usize));
    let cases = [
        (format!("{good}\nnot json\n"), "line 2"),
        (
            format!("{good}\n{{\"seed\":1,\"initial\":1,\"steps\":[]}}\n"),
            "at least one step",
        ),
        (good.replace("\"seed\"", "\"sede\""), "unknown field"),
        (long, "byte limit"),
    ];
    for (input, want) in cases {
        let mut writer =
            TrajectoryWriter::new(io::sink(), Format::Arrow, SCALAR, GroupLimits::default())
                .unwrap();
        let error = import_episodes(input.as_bytes(), None, &mut writer).unwrap_err();
        assert!(error.to_string().contains(want), "{error}");
    }
}

#[test]
fn the_command_exports_and_never_replaces_a_file() {
    let folder = tempfile::tempdir().unwrap();
    let input = folder.path().join("run.jsonl");
    let output = folder.path().join("run.parquet");
    std::fs::write(&input, "{\"seed\":1,\"initial\":1,\"steps\":[{\"action\":1,\"observation\":2,\"reward\":1.0,\"terminated\":true,\"truncated\":false}]}\n").unwrap();
    let run = |output| {
        std::process::Command::new(env!("CARGO_BIN_EXE_wasmer-replay-dataset"))
            .args([&input, output])
            .arg("policy-7")
            .output()
            .unwrap()
    };
    let first = run(&output);
    assert!(first.status.success());
    assert_eq!(first.stdout, b"1 episodes\n");
    let bytes = std::fs::read(&output).unwrap();
    assert!(!run(&output).status.success());
    assert_eq!(std::fs::read(&output).unwrap(), bytes);
    std::fs::write(&input, "broken\n").unwrap();
    assert!(!run(&folder.path().join("bad.arrow")).status.success());
    let mut names: Vec<_> = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["run.jsonl", "run.parquet"],
        "no partial file is left"
    );
}
