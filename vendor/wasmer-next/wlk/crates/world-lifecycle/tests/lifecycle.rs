//! The state machine over every state and verb, and the record's wire rules.

use wlk_world_lifecycle::{
    ImageRef, LifecycleError, MAX_REASON_BYTES, MAX_RECORD_BYTES, RECORD_VERSION, RecordError,
    Transition, Verb, WorldId, WorldRecord, WorldState,
};

use Verb::*;
use WorldState::*;

/// Written out again here, not derived from the crate, so that a changed rule
/// has to be changed in two places.
const LEGAL: [(WorldState, WorldState, &[Verb]); 15] = [
    (Ready, Ready, &[Checkpoint, Fork, Restore]),
    (Ready, Running, &[Run]),
    (Ready, Hibernated, &[Hibernate]),
    (Ready, Failed, &[Fail]),
    (Ready, Deleted, &[Delete]),
    (Running, Ready, &[Pause]),
    (Running, Failed, &[Fail]),
    (Hibernated, Ready, &[Wake]),
    (Hibernated, Migrating, &[Migrate]),
    (Hibernated, Failed, &[Fail]),
    (Hibernated, Deleted, &[Delete]),
    (Migrating, Hibernated, &[CompleteMigration]),
    (Migrating, Failed, &[Fail]),
    (Failed, Ready, &[Restore]),
    (Failed, Deleted, &[Delete]),
];

fn image(tag: u8) -> ImageRef {
    ImageRef {
        location: format!("/images/{tag}"),
        digest: [tag; 32],
    }
}

fn transition(verb: Verb, tag: u8) -> Option<Transition> {
    Some(match verb {
        Run => Transition::Run,
        Pause => Transition::Pause,
        Checkpoint => Transition::Checkpoint(image(tag)),
        Hibernate => Transition::Hibernate(image(tag)),
        Wake => Transition::Wake,
        Restore => Transition::Restore,
        Migrate => Transition::Migrate,
        CompleteMigration => Transition::CompleteMigration(image(tag)),
        Fail => Transition::Fail(format!("reason {tag}")),
        Delete => Transition::Delete,
        Fork => return None,
    })
}

/// A record in `state`, with a checkpoint wherever one is allowed. Goes
/// through the wire format, the only way to reach `Migrating` today.
fn record_in(state: WorldState) -> WorldRecord {
    let hex = "ab".repeat(32);
    let mut json = serde_json::json!({
        "version": RECORD_VERSION,
        "id": "01".repeat(16),
        "state": state,
        "generation": 7,
    });
    if state != Deleted {
        json["checkpoint"] = serde_json::json!({"location": "/c", "digest": hex});
    }
    if matches!(state, Hibernated | Migrating) {
        json["image"] = serde_json::json!({"location": "/h", "digest": hex});
    }
    if state == Failed {
        json["reason"] = "host died".into();
    }
    WorldRecord::from_json(json.to_string().as_bytes()).unwrap()
}

#[test]
fn every_state_pair_is_reached_by_exactly_the_listed_verbs() {
    for from in WorldState::ALL {
        for to in WorldState::ALL {
            let expected = LEGAL
                .into_iter()
                .find(|(f, t, _)| (*f, *t) == (from, to))
                .map_or(&[][..], |(_, _, verbs)| verbs);
            for verb in Verb::ALL {
                assert_eq!(
                    from.next(verb) == Ok(to),
                    expected.contains(&verb),
                    "{from} -> {to} by {verb}"
                );
            }
        }
    }
}

#[test]
fn every_state_and_verb_either_applies_or_returns_the_typed_error() {
    let (mut applied, mut illegal, mut unimplemented) = (0, 0, 0);
    for from in WorldState::ALL {
        for verb in Verb::ALL {
            let to = LEGAL
                .into_iter()
                .find(|(f, _, verbs)| *f == from && verbs.contains(&verb))
                .map(|(_, to, _)| to);
            let before = record_in(from);
            let mut record = before.clone();
            let result = match transition(verb, 9) {
                Some(change) => record.apply(change),
                None => record.fork(WorldId::from_bytes([2; 16])).map(|child| {
                    assert_eq!(child.state(), Ready);
                    assert_eq!(child.parent(), Some(record.id()));
                    assert_eq!(child.checkpoint(), None);
                }),
            };
            match to {
                None => {
                    illegal += 1;
                    assert_eq!(result, Err(LifecycleError::Illegal { verb, from }));
                    assert_eq!(record, before);
                }
                Some(_) if matches!(verb, Migrate | CompleteMigration) => {
                    unimplemented += 1;
                    assert_eq!(result, Err(LifecycleError::Unimplemented(verb)));
                    assert_eq!(record, before);
                }
                Some(to) => {
                    applied += 1;
                    assert_eq!(result, Ok(()), "{from} by {verb}");
                    assert_eq!(record.state(), to);
                    let steps = u64::from(verb != Fork);
                    assert_eq!(record.generation(), before.generation() + steps);
                }
            }
        }
    }
    assert_eq!((applied, unimplemented, illegal), (15, 2, 49));
}

/// Random walks: whatever is asked of a record, it stays valid on the wire,
/// a refusal changes nothing, and each reference is kept exactly as long as
/// its state needs it.
#[test]
fn random_walks_keep_the_record_valid() {
    // SplitMix64, so that a failure repeats.
    let mut seed = 0x0c71_0001_u64;
    let mut random = move || {
        seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    for walk in 0..500_u32 {
        let mut bytes = [0; 16];
        bytes[..4].copy_from_slice(&walk.to_be_bytes());
        let mut record = WorldRecord::new(WorldId::from_bytes(bytes));
        for step in 0..100_u8 {
            // Bias away from the final state so that walks are long.
            let verb = match Verb::ALL[random() as usize % Verb::ALL.len()] {
                Delete if random() % 8 != 0 => continue,
                verb => verb,
            };
            let before = record.clone();
            let Some(change) = transition(verb, step) else {
                continue;
            };
            match record.apply(change) {
                Err(_) => assert_eq!(record, before),
                Ok(()) => {
                    let checkpoint = match verb {
                        Checkpoint => Some(image(step)),
                        Delete => None,
                        _ => before.checkpoint().cloned(),
                    };
                    assert_eq!(record.checkpoint(), checkpoint.as_ref());
                    assert_eq!(record.image().is_some(), record.state() == Hibernated);
                    assert_eq!(record.reason().is_some(), record.state() == Failed);
                }
            }
            let decoded = WorldRecord::from_json(&record.to_json().unwrap()).unwrap();
            assert_eq!(decoded, record);
        }
    }
}

#[test]
fn restore_needs_a_checkpoint_and_a_fork_needs_its_own_id() {
    let mut record = WorldRecord::new(WorldId::from_bytes([1; 16]));
    assert_eq!(
        record.apply(Transition::Restore),
        Err(LifecycleError::NoCheckpoint)
    );
    assert_eq!(record.fork(record.id()), Err(LifecycleError::SameId));
}

#[test]
fn the_wire_format_is_fixed() {
    let mut record = WorldRecord::new(WorldId::from_bytes([0x0f; 16]))
        .fork(WorldId::from_bytes([0xa0; 16]))
        .unwrap();
    record
        .apply(Transition::Hibernate(ImageRef {
            location: "/w".into(),
            digest: [0xc3; 32],
        }))
        .unwrap();
    let expected = format!(
        r#"{{"version":1,"id":"{}","parent":"{}","state":"hibernated","generation":1,"image":{{"location":"/w","digest":"{}"}}}}"#,
        "a0".repeat(16),
        "0f".repeat(16),
        "c3".repeat(32)
    );
    assert_eq!(record.to_json().unwrap(), expected.as_bytes());
    let id = record.id();
    assert_eq!(id.to_string().parse::<WorldId>().unwrap(), id);
}

#[test]
fn records_that_break_a_rule_are_refused() {
    let edit = |state, change: &dyn Fn(&mut serde_json::Value)| {
        let bytes = record_in(state).to_json().unwrap();
        let mut json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        change(&mut json);
        WorldRecord::from_json(json.to_string().as_bytes())
    };
    assert!(edit(Ready, &|_| {}).is_ok());
    // A newer record, whether or not it also has fields this build cannot read.
    let newer = RECORD_VERSION + 1;
    let versions = [
        edit(Ready, &|j| j["version"] = newer.into()),
        edit(Ready, &|j| {
            j["version"] = newer.into();
            j["region"] = "eu".into();
        }),
    ];
    for result in versions {
        assert!(matches!(result, Err(RecordError::Version(v)) if v == newer));
    }
    let refused = [
        edit(Ready, &|j| j["region"] = "eu".into()),
        edit(Ready, &|j| j["state"] = "paused".into()),
        edit(Ready, &|j| j["id"] = "AB".repeat(16).into()),
        edit(Ready, &|j| j["id"] = "ab".repeat(15).into()),
        edit(Ready, &|j| j["id"] = "é".repeat(16).into()),
        edit(Ready, &|j| j["parent"] = j["id"].clone()),
        edit(Ready, &|j| j["image"] = j["checkpoint"].clone()),
        edit(Ready, &|j| j["reason"] = "none".into()),
        edit(Hibernated, &|j| j["image"] = serde_json::Value::Null),
        edit(Migrating, &|j| j["image"] = serde_json::Value::Null),
        edit(Failed, &|j| j["reason"] = serde_json::Value::Null),
        edit(Deleted, &|j| {
            j["checkpoint"] = serde_json::json!({"location": "", "digest": "00".repeat(32)});
        }),
    ];
    for (case, result) in refused.into_iter().enumerate() {
        assert!(matches!(result, Err(RecordError::Json(_))), "case {case}");
    }
    // The rules hold for a plain serde decode too, not only `from_json`.
    let bad = String::from_utf8(record_in(Ready).to_json().unwrap())
        .unwrap()
        .replace("ready", "failed");
    assert!(serde_json::from_str::<WorldRecord>(&bad).is_err());
    assert!(matches!(
        WorldRecord::from_json(&vec![b' '; MAX_RECORD_BYTES + 1]),
        Err(RecordError::TooLarge(_))
    ));
}

#[test]
fn a_long_failure_reason_cannot_make_a_record_unstorable() {
    // Control characters take six bytes each in JSON, the worst case.
    for text in ["\u{1}", "é", "\u{1f30d}"] {
        let mut record = record_in(Running);
        record
            .apply(Transition::Fail(text.repeat(MAX_RECORD_BYTES)))
            .unwrap();
        let kept = record.reason().unwrap();
        assert!(kept.len() <= MAX_REASON_BYTES && kept.len() > MAX_REASON_BYTES - 4);
        assert_eq!(
            WorldRecord::from_json(&record.to_json().unwrap()).unwrap(),
            record
        );
    }
}
