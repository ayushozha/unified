//! Record a real WebAssembly environment with the existing recorders, export
//! it, load it back and compare every field.
use sha2::{Digest as _, Sha256};
use std::{fs::File, io::Cursor, path::Path};
use wasmer_replay_dataset::*;
use wasmer_world::{Limits, Program, World};
use wlk_record::Recorder;
use wlk_syscalls::TaskId;

const GUEST: &[u8] = include_bytes!("../../world/tests/fixtures/episode.wat");
const TAPE: wlk_record::Limits = wlk_record::Limits {
    bytes: 1 << 20,
    events: 10_000,
};
const SCALAR: Kinds = Kinds {
    observation: Kind::Int32,
    action: Kind::Int32,
};
const BINARY: Kinds = Kinds {
    observation: Kind::Binary,
    action: Kind::Binary,
};
/// Small enough that every test crosses several row groups.
const GROUPS: GroupLimits = GroupLimits {
    rows: 7,
    bytes: 1 << 20,
};

fn program() -> Program {
    Program::compile(GUEST, Limits::default()).unwrap()
}

/// Hash the checkpoint file, which holds memory, private globals and position.
fn digest(world: &World, folder: &Path) -> Digest {
    let path = folder.join("state.wchk");
    world.save(&path).unwrap();
    Sha256::digest(std::fs::read(path).unwrap()).into()
}

/// Actions for a seed. Seeds divisible by 3 terminate, by 5 truncate.
fn actions(seed: u64) -> Vec<i32> {
    let mut actions: Vec<i32> = (0..10 + seed as i32).map(|i| 4 + i % 9).collect();
    match seed {
        s if s % 3 == 0 => actions.push(2),
        s if s % 5 == 0 => actions.push(3),
        _ => {}
    }
    actions
}

fn record(program: &Program, seed: u64) -> EpisodeRecord {
    let mut world = program.create();
    let initial = world.reset_episode(seed).unwrap();
    let steps = actions(seed)
        .into_iter()
        .map(|action| {
            let step = world.step(action).unwrap();
            StepRecord {
                action,
                observation: step.observation,
                reward: step.reward,
                terminated: step.terminated,
                truncated: step.truncated,
            }
        })
        .collect();
    EpisodeRecord {
        seed,
        initial,
        steps,
    }
}

fn json_lines(episodes: &[EpisodeRecord]) -> Vec<u8> {
    let mut out = Vec::new();
    for episode in episodes {
        serde_json::to_writer(&mut out, episode).unwrap();
        out.push(b'\n');
    }
    out
}

/// Rebuild the recording from the exported rows alone.
fn rebuild(rows: &[Row]) -> Vec<EpisodeRecord> {
    let scalar = |value: &Value| match value {
        Value::Int32(value) => *value,
        Value::Binary(_) => panic!("expected a number"),
    };
    let mut episodes: Vec<EpisodeRecord> = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        if row.frame_index == 0 {
            episodes.push(EpisodeRecord {
                seed: row.seed.unwrap(),
                initial: scalar(&row.observation),
                steps: Vec::new(),
            });
        }
        let next = row
            .next_observation
            .as_ref()
            .unwrap_or_else(|| &rows[i + 1].observation);
        episodes.last_mut().unwrap().steps.push(StepRecord {
            action: scalar(&row.action),
            observation: scalar(next),
            reward: row.reward,
            terminated: row.terminated,
            truncated: row.truncated,
        });
    }
    episodes
}

#[test]
fn json_lines_survive_a_round_trip_and_still_match_the_guest() {
    assert_eq!(MAX_EPISODE_BYTES, wasmer_world::MAX_EPISODE_BYTES);
    let program = program();
    let episodes: Vec<_> = (1..=12).map(|seed| record(&program, seed)).collect();
    let source = json_lines(&episodes);
    let folder = tempfile::tempdir().unwrap();
    for format in [Format::Arrow, Format::Parquet] {
        let path = folder.path().join("run");
        let file = File::create(&path).unwrap();
        let mut writer = TrajectoryWriter::new(file, format, SCALAR, GROUPS).unwrap();
        let count = import_episodes(Cursor::new(&source), Some("policy-7"), &mut writer).unwrap();
        assert_eq!(count, episodes.len());
        writer.finish().unwrap();

        let reader = Reader::open(File::open(&path).unwrap()).unwrap();
        let rows: Vec<Row> = reader.rows().unwrap().collect::<Result<_, _>>().unwrap();
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row.index, i as i64);
            assert_eq!(row.done, row.terminated || row.truncated);
            assert_eq!(row.policy_version.as_deref(), Some("policy-7"));
            // This recorder has no clock and no digest, so neither is invented.
            assert_eq!((row.timestamp, row.state_digest), (None, None));
        }
        assert!(rows.iter().any(|row| row.terminated));
        assert!(rows.iter().any(|row| row.truncated));
        let rebuilt = rebuild(&rows);
        assert_eq!(rebuilt, episodes);
        assert_eq!(json_lines(&rebuilt), source);
        // The existing verifier replays the exported run on the real guest.
        let report = program
            .verify_parity(Cursor::new(json_lines(&rebuilt)), Some(episodes.len()))
            .unwrap();
        assert_eq!((report.matched, report.failed), (episodes.len(), 0));
    }
}

#[test]
fn a_tape_exports_time_digests_and_bytes() {
    let folder = tempfile::tempdir().unwrap();
    let mut world = program().create();
    let first = world.reset_episode(9).unwrap().to_le_bytes();
    let start = digest(&world, folder.path());
    let clock = std::time::Instant::now();
    let recorder = Recorder::new(TAPE).unwrap();
    let mut expected = Vec::new();
    for action in actions(9) {
        let step = world.step(action).unwrap();
        let state = digest(&world, folder.path());
        let seconds = clock.elapsed().as_secs_f64();
        let mut output = step.observation.to_le_bytes().to_vec();
        output.extend(step.reward.to_le_bytes());
        output.extend([u8::from(step.terminated), u8::from(step.truncated)]);
        output.extend(seconds.to_le_bytes());
        recorder
            .step(TaskId(1), &action.to_le_bytes(), &output, &state)
            .unwrap();
        expected.push((action, step, seconds, state));
    }
    let tape = recorder.export().unwrap();
    let episode = Episode {
        seed: Some(9),
        policy_version: None,
        initial: State {
            observation: Bytes::Binary(&first),
            digest: Some(start),
        },
    };
    fn decode<'a>(input: &'a [u8], output: &'a [u8], delta: &'a [u8]) -> Result<Step<'a>, Error> {
        let bad = || Error::Input("unexpected step payload");
        let (observation, rest) = output.split_at_checked(4).ok_or_else(bad)?;
        let (reward, rest) = rest.split_first_chunk().ok_or_else(bad)?;
        let (flags, seconds) = rest.split_first_chunk::<2>().ok_or_else(bad)?;
        Ok(Step {
            timestamp: Some(f64::from_le_bytes(seconds.try_into().map_err(|_| bad())?)),
            action: Bytes::Binary(input),
            reward: f64::from_le_bytes(*reward),
            terminated: flags[0] != 0,
            truncated: flags[1] != 0,
            next: State {
                observation: Bytes::Binary(observation),
                digest: Some(delta.try_into().map_err(|_| bad())?),
            },
        })
    }
    for format in [Format::Arrow, Format::Parquet] {
        let path = folder.path().join("tape");
        let file = File::create(&path).unwrap();
        let mut writer = TrajectoryWriter::new(file, format, BINARY, GROUPS).unwrap();
        let count = import_tape(&tape, TAPE, episode, &mut writer, decode).unwrap();
        writer.finish().unwrap();
        assert_eq!(count, expected.len());

        let reader = Reader::open(File::open(&path).unwrap()).unwrap();
        let rows: Vec<Row> = reader.rows().unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(rows.len(), expected.len());
        let mut before = (first.to_vec(), start);
        for (i, (row, (action, step, seconds, state))) in rows.iter().zip(&expected).enumerate() {
            let after = (step.observation.to_le_bytes().to_vec(), *state);
            let last = i + 1 == expected.len();
            let want = Row {
                index: i as i64,
                episode_index: 0,
                frame_index: i as i64,
                timestamp: Some(*seconds),
                observation: Value::Binary(before.0),
                state_digest: Some(before.1),
                action: Value::Binary(action.to_le_bytes().to_vec()),
                reward: step.reward,
                done: last,
                terminated: step.terminated,
                truncated: step.truncated,
                next_observation: last.then(|| Value::Binary(after.0.clone())),
                next_state_digest: last.then_some(after.1),
                seed: Some(9),
                policy_version: None,
            };
            assert_eq!(*row, want);
            before = after;
        }
    }

    let mut damaged = tape.clone();
    damaged[20] ^= 1;
    let mut writer = TrajectoryWriter::new(Vec::new(), Format::Arrow, BINARY, GROUPS).unwrap();
    assert!(matches!(
        import_tape(&damaged, TAPE, episode, &mut writer, decode),
        Err(Error::Tape(wlk_record::Error::Corrupt))
    ));
}

#[test]
fn a_forked_world_exports_its_tree_and_the_digests_find_the_states() {
    let folder = tempfile::tempdir().unwrap();
    for format in [Format::Arrow, Format::Parquet] {
        let steps = File::create(folder.path().join("steps")).unwrap();
        let tree = File::create(folder.path().join("tree")).unwrap();
        let mut steps = TrajectoryWriter::new(steps, format, SCALAR, GROUPS).unwrap();
        let mut tree = TreeWriter::new(tree, format, GROUPS).unwrap();

        let mut root = program().create();
        let observation = root.reset_episode(5).unwrap();
        let root_state = State {
            observation: Bytes::Int32(observation),
            digest: Some(digest(&root, folder.path())),
        };
        // Equal states must hash alike, or a digest could not find its checkpoint.
        assert_eq!(root_state.digest, Some(digest(&root.fork(), folder.path())));
        let root_node = tree
            .push(NewNode {
                state_digest: root_state.digest,
                visits: Some(12),
                ..NewNode::default()
            })
            .unwrap();
        let mut expected = vec![(None, 0, root_state.digest)];
        // Three children of the root, each with three children of its own.
        for a in 4..7 {
            let mut child = root.fork();
            let first = child.step(a).unwrap();
            let child_digest = Some(digest(&child, folder.path()));
            let mut child_node = None;
            for b in 7..10 {
                let mut leaf = child.fork();
                let second = leaf.step(b).unwrap();
                let leaf_digest = Some(digest(&leaf, folder.path()));
                let episode = steps
                    .begin(Episode {
                        seed: Some(5),
                        policy_version: Some("search"),
                        initial: root_state,
                    })
                    .unwrap();
                for (action, step, digest, parent) in [
                    (a, first, child_digest, Some(root_node)),
                    (b, second, leaf_digest, None),
                ] {
                    let frame = steps
                        .step(Step {
                            timestamp: None,
                            action: Bytes::Int32(action),
                            reward: step.reward,
                            terminated: false,
                            truncated: false,
                            next: State {
                                observation: Bytes::Int32(step.observation),
                                digest,
                            },
                        })
                        .unwrap();
                    // The shared first step makes one node, not three.
                    if frame == 0 && child_node.is_some() {
                        continue;
                    }
                    let parent = parent.or(child_node);
                    let node = tree
                        .push(NewNode {
                            parent,
                            state_digest: digest,
                            step: Some((episode, frame)),
                            visits: Some(1),
                            value: Some(step.reward),
                        })
                        .unwrap();
                    expected.push((parent, frame + 1, digest));
                    if frame == 0 {
                        child_node = Some(node);
                    }
                }
            }
        }
        steps.finish().unwrap();
        tree.finish().unwrap();

        let open = |name| Reader::open(File::open(folder.path().join(name)).unwrap()).unwrap();
        let rows: Vec<Row> = open("steps").rows().unwrap().map(Result::unwrap).collect();
        let nodes: Vec<Node> = open("tree").nodes().unwrap().map(Result::unwrap).collect();
        assert_eq!((rows.len(), nodes.len()), (18, 13));
        for (i, (node, want)) in nodes.iter().zip(&expected).enumerate() {
            assert_eq!((node.tree_index, node.node_index), (0, i as i64));
            assert_eq!((node.parent_index, node.depth, node.state_digest), *want);
        }
        assert_eq!((nodes[0].visits, nodes[0].value), (Some(12), None));
        // Follow each link: the step must lead from the parent state to the node state.
        for node in &nodes[1..] {
            let at = rows
                .iter()
                .position(|row| {
                    Some(row.episode_index) == node.episode_index
                        && Some(row.frame_index) == node.frame_index
                })
                .unwrap();
            let parent = &nodes[node.parent_index.unwrap() as usize];
            let after = rows[at]
                .next_state_digest
                .or_else(|| rows[at + 1].state_digest);
            assert_eq!(rows[at].state_digest, parent.state_digest);
            assert_eq!(after, node.state_digest);
            assert_eq!(Some(rows[at].reward), node.value);
        }
        let unique: std::collections::HashSet<_> = nodes.iter().map(|n| n.state_digest).collect();
        assert!(unique.len() > 4, "forks must reach different states");
    }
}
