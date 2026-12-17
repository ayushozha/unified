use wasmer_world::{Error, Limits, Program, Value, World};

const SOURCE: &[u8] = include_bytes!("fixtures/counter.wat");

fn program() -> Program {
    Program::compile(
        SOURCE,
        Limits {
            pages: 2,
            fuel: 1000,
        },
    )
    .unwrap()
}

fn call(w: &mut World, name: &str, argument: i32) -> i32 {
    let values = w.call(name, &[Value::I32(argument)]).unwrap();
    match &*values {
        [Value::I32(n)] => *n,
        other => panic!("unexpected result {other:?}"),
    }
}

#[test]
fn forks_keep_memory_and_hidden_globals_separate() {
    let mut root = program().create();
    assert_eq!(call(&mut root, "step", 5), 6);
    let checkpoint = root.snapshot();
    let mut other = root.fork();
    for i in 1..=64 {
        assert_eq!(call(&mut root, "step", 3), 6 + 4 * i);
        assert_eq!(call(&mut other, "step", -3), 6 - 2 * i);
    }
    other.rewind(&checkpoint).unwrap();
    assert_eq!(call(&mut other, "step", 1), 8);
    root.reset();
    assert_eq!(call(&mut root, "step", 1), 2);
}

#[test]
fn rejects_foreign_handles_bad_signatures_and_missing_exports() {
    let mut world = program().create();
    assert_eq!(call(&mut world, "step", 2), 3);
    assert!(matches!(
        world.rewind(&program().create().snapshot()),
        Err(Error::ForeignSnapshot)
    ));
    assert!(matches!(world.call("step", &[]), Err(Error::Signature)));
    assert!(matches!(
        world.call("step", &[Value::I64(5)]),
        Err(Error::Signature)
    ));
    assert!(matches!(world.call("missing", &[]), Err(Error::Missing(_))));
    assert_eq!(call(&mut world, "step", 0), 4);
}

#[test]
fn failed_calls_cannot_publish_partial_state() {
    let mut world = program().create();
    assert_eq!(call(&mut world, "step", 1), 2);
    for i in 1..=8 {
        assert!(matches!(world.call("trap", &[]), Err(Error::Trap(_))));
        assert!(matches!(world.call("spin", &[]), Err(Error::Exhausted)));
        assert_eq!(call(&mut world, "step", 1), 2 + 2 * i);
    }
}

#[test]
fn memory_growth_is_bounded_and_rewind_clears_new_pages() {
    let mut world = program().create();
    let start = world.snapshot();
    assert_eq!(call(&mut world, "grow", 1), 1);
    assert_eq!(world.pages(), 2);
    assert_eq!(call(&mut world, "grow", 1), -1);
    world
        .call("write", &[Value::I32(65536), Value::I32(123)])
        .unwrap();
    assert_eq!(call(&mut world, "read", 65536), 123);
    world.rewind(&start).unwrap();
    assert_eq!(world.pages(), 1);
    assert!(matches!(
        world.call("read", &[Value::I32(65536)]),
        Err(Error::Trap(_))
    ));
    assert_eq!(call(&mut world, "grow", 1), 1);
    assert_eq!(call(&mut world, "read", 65536), 0);
}

#[test]
fn reject_invalid_limits_imports_and_uncheckpointed_state() {
    for (pages, fuel) in [(0, 1), (1, 0), (u32::MAX, 10)] {
        assert!(matches!(
            Program::compile(SOURCE, Limits { pages, fuel }),
            Err(Error::Config(_))
        ));
    }
    for input in [
        "not wasm",
        "(module)",
        r#"(module (memory 1))"#,
        r#"(module (memory (export "memory") 257))"#,
        r#"(module (import "env" "read" (func)) (memory (export "m") 1))"#,
        r#"(module (memory (export "m") 1) (table 1 funcref))"#,
        r#"(module (memory (export "m") 1) (data "bytes"))"#,
        r#"(module (memory (export "m") 1) (func $init) (start $init))"#,
    ] {
        assert!(
            Program::compile(input, Limits::default()).is_err(),
            "{input}"
        );
    }
}

#[test]
fn workers_can_take_branches_without_cross_talk() {
    let root = program().create();
    let workers: Vec<_> = (0..4)
        .map(|n| {
            let mut child = root.fork();
            std::thread::spawn(move || {
                for i in 1..=32 {
                    assert_eq!(call(&mut child, "step", n), (n + 1) * i);
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
}

#[test]
fn snapshot_bytes_outlive_branches_and_worker_switches() {
    let mut a = program().create();
    assert_eq!(call(&mut a, "step", 17), 18);
    let saved = a.snapshot();
    let bytes = saved.memory();
    let mut b = program().create();
    assert_eq!(call(&mut b, "step", 10), 11);
    assert_eq!(call(&mut a, "step", 4), 23);
    assert_eq!(call(&mut b, "step", 3), 15);
    drop((a, b));
    assert_eq!(&bytes[..4], &17_i32.to_le_bytes());
    assert_eq!(bytes.len(), 65536);
}

#[test]
fn restore_after_growth_and_trap_on_another_thread() {
    let mut a = program().create();
    assert_eq!(call(&mut a, "grow", 1), 1);
    a.call("write", &[Value::I32(65536), Value::I32(77)])
        .unwrap();
    let snapshot = a.snapshot();
    let mut moved = std::thread::spawn(move || {
        let mut b = a;
        b.reset();
        assert!(matches!(b.call("spin", &[]), Err(Error::Exhausted)));
        b.rewind(&snapshot).unwrap();
        b
    })
    .join()
    .unwrap();
    assert_eq!(call(&mut moved, "read", 65536), 77);
}

#[test]
fn bindings_read_the_declared_parameter_order() {
    use wasmer_world::Type;
    let world = program().create();
    assert_eq!(world.parameters("write").unwrap(), [Type::I32, Type::I32]);
    assert!(world.parameters("spin").unwrap().is_empty());
    assert!(matches!(world.parameters("memory"), Err(Error::Missing(_))));
    assert!(matches!(
        world.parameters("unknown"),
        Err(Error::Missing(_))
    ));
}

#[test]
fn builders_derive_independent_limits_and_preserve_defaults() {
    let template = World::builder(SOURCE).pages(1);
    let mut original = template.create().unwrap();
    let larger = template.clone().pages(2).fuel(1000).compile().unwrap();
    let mut allowed = larger.create();
    assert_eq!(call(&mut original, "grow", 1), -1);
    assert_eq!(call(&mut allowed, "grow", 1), 1);
    assert_eq!(larger.create().pages(), 1);
    assert!(matches!(
        template.clone().pages(0).create(),
        Err(Error::Config(_))
    ));
    assert!(matches!(
        template.clone().fuel(0).compile(),
        Err(Error::Config(_))
    ));
    assert_eq!(call(&mut template.create().unwrap(), "grow", 1), -1);
    let mut defaults = World::create(SOURCE).unwrap();
    assert_eq!(call(&mut defaults, "grow", 1), 1);
    let mut limited = template.fuel(1).create().unwrap();
    assert!(matches!(
        limited.call("step", &[Value::I32(1)]),
        Err(Error::Exhausted)
    ));
}

const ENV: &[u8] = include_bytes!("fixtures/episode.wat");

#[test]
fn steps_restore_the_episode_cursor_and_both_stop_conditions() {
    let mut w = World::create(ENV).unwrap();
    assert_eq!(w.reset_episode(7).unwrap(), 7);
    assert_eq!(w.step(1).unwrap().number, 1);
    let active = w.snapshot();
    let last = w.step(2).unwrap();
    assert!(last.terminated && !last.truncated);
    assert_eq!((last.observation, last.reward, last.number), (10, 2.0, 2));
    let terminal = w.snapshot();
    assert!(matches!(w.fork().step(0), Err(Error::ResetRequired)));
    w.rewind(&active).unwrap();
    let cut = w.step(3).unwrap();
    assert_eq!((cut.observation, cut.number), (11, 2));
    assert!(cut.truncated && !cut.terminated);
    assert!(matches!(w.step(1), Err(Error::ResetRequired)));
    w.reset_episode(0).unwrap();
    assert_eq!(w.step(1).unwrap().number, 1);
    w.rewind(&terminal).unwrap();
    assert!(matches!(w.step(1), Err(Error::ResetRequired)));
}

#[test]
fn invalid_transition_and_failed_reset_are_atomic() {
    let mut w = World::create(ENV).unwrap();
    w.reset_episode(4).unwrap();
    let before = w.snapshot();
    assert!(matches!(w.reset_episode(99), Err(Error::Trap(_))));
    assert!(matches!(w.step(-1), Err(Error::Trap(_))));
    for action in [-2, -3] {
        assert!(matches!(w.step(action), Err(Error::Transition(_))));
    }
    assert_eq!(before.memory(), w.snapshot().memory());
    let step = w.step(1).unwrap();
    assert_eq!((step.observation, step.number), (5, 1));
    let mut raw = program().create();
    assert!(matches!(raw.step(10), Err(Error::Transition(_))));
    assert_eq!(call(&mut raw, "step", 2), 3);
}

#[test]
fn batch_rejects_invalid_configuration_and_input_lengths() {
    let w = World::create(ENV).unwrap();
    for (size, threads) in [(0, None), (usize::MAX, None), (2, Some(0)), (1, Some(2))] {
        assert!(matches!(
            wasmer_world::Pool::new(&w, size, threads),
            Err(Error::Config(_))
        ));
    }
    let mut pool = wasmer_world::Pool::new(&w, 2, Some(1)).unwrap();
    assert_eq!((pool.size(), pool.workers()), (2, 1));
    assert!(matches!(pool.step_batch(&[1]), Err(Error::Config(_))));
    assert!(matches!(
        pool.reset_batch(&[Some(1); 3]),
        Err(Error::Config(_))
    ));
    assert_eq!(pool.step_batch(&[1, 1]).unwrap()[0].observation, 1);
}

#[test]
fn batch_matches_independent_lanes_across_thread_counts() {
    let mut template = World::create(ENV).unwrap();
    template.reset_episode(5).unwrap();
    template.step(1).unwrap();
    for threads in [Some(1), None] {
        let mut pool = wasmer_world::Pool::new(&template, 8, threads).unwrap();
        let actions = [0, 1, 4, 5, 6, 7, 8, 9];
        for turn in 1..=64 {
            let result = pool.step_batch(&actions).unwrap();
            for (step, action) in result.iter().zip(actions) {
                assert_eq!(step.observation, 6 + action * turn);
                assert_eq!(step.number, (turn + 1) as u64);
                assert_eq!(step.reward, f64::from(action));
            }
        }
    }
    assert_eq!(template.step(1).unwrap().observation, 7);
}

#[test]
fn batch_failures_never_publish_an_earlier_lane() {
    let mut pool = wasmer_world::Pool::new(&World::create(ENV).unwrap(), 3, None).unwrap();
    pool.reset_batch(&[Some(2), Some(4), Some(8)]).unwrap();
    for _ in 0..8 {
        assert!(matches!(
            pool.step_batch(&[1, -2, -1]),
            Err(Error::Batch { lane: 1, .. })
        ));
        assert!(matches!(
            pool.reset_batch(&[Some(7), None, Some(99)]),
            Err(Error::Batch { lane: 2, .. })
        ));
    }
    let result = pool.step_batch(&[1, 2, 3]).unwrap();
    assert!(result[1].terminated && result[2].truncated);
    assert_eq!(
        result.iter().map(|r| r.observation).collect::<Vec<_>>(),
        [3, 6, 11]
    );
    assert!(matches!(
        pool.step_batch(&[1; 3]),
        Err(Error::Batch { lane: 1, .. })
    ));
    assert_eq!(
        pool.reset_batch(&[None, Some(1), Some(2)]).unwrap(),
        [None, Some(1), Some(2)]
    );
    let result = pool.step_batch(&[1; 3]).unwrap();
    assert_eq!((result[0].number, result[0].observation), (2, 4));
    assert_eq!((result[1].number, result[1].observation), (1, 2));
}

#[test]
fn checkpoint_round_trips_grown_memory_and_private_globals() {
    let path = tempfile::tempdir().unwrap();
    let file = path.path().join("branch.wchk");
    let mut source = program().create();
    assert_eq!(call(&mut source, "step", 8), 9);
    assert_eq!(call(&mut source, "grow", 1), 1);
    source
        .call("write", &[Value::I32(65536), Value::I32(71)])
        .unwrap();
    source.save(&file).unwrap();
    drop(source);
    let data = std::fs::read(&file).unwrap();
    assert!(data.len() < 65536);
    assert!(wasmer::WorldCheckpointArchive::from_bytes_with_metadata_limit(data, 1).is_err());
    let mut restored = program().create();
    restored.restore(&file).unwrap();
    assert_eq!(restored.pages(), 2);
    assert_eq!(call(&mut restored, "read", 65536), 71);
    assert_eq!(call(&mut restored, "step", 1), 11);
}

#[test]
fn checkpoint_rollback_covers_identity_corruption_and_terminal_state() {
    let path = tempfile::tempdir().unwrap();
    let file = path.path().join("episode.wchk");
    let mut world = World::create(ENV).unwrap();
    world.reset_episode(5).unwrap();
    world.step(2).unwrap();
    world.save(&file).unwrap();
    let mut other = World::builder(ENV).fuel(1234).create().unwrap();
    assert!(matches!(other.restore(&file), Err(Error::Checkpoint(_))));
    assert_eq!(other.step(1).unwrap().observation, 1);
    world.reset_episode(10).unwrap();
    world.restore(&file).unwrap();
    assert!(matches!(world.step(1), Err(Error::ResetRequired)));
    let mut data = std::fs::read(&file).unwrap();
    data[23] ^= 1;
    std::fs::write(&file, data).unwrap();
    assert!(matches!(world.restore(&file), Err(Error::Checkpoint(_))));
    assert!(matches!(world.step(1), Err(Error::ResetRequired)));
}

#[test]
fn parity_reports_the_first_mismatch_and_checks_subsequent_runs() {
    let p = World::builder(ENV).compile().unwrap();
    let row = |seed, observation, reward| {
        serde_json::json!({
        "seed":seed,"initial":seed,"steps":[{
            "action":1,"observation":observation,"reward":reward,"terminated":false,"truncated":false
        }]
    }).to_string()
    };
    let text = [
        row(2, 3, 1.0),
        row(3, 4, 1.0000000000000002),
        row(99, 100, 1.0),
        row(8, 9, 1.0),
    ]
    .join("\n");
    let report = p.verify_parity(text.as_bytes(), Some(4)).unwrap();
    assert_eq!((report.matched, report.failed), (2, 2));
    let first = report.first_mismatch.unwrap();
    assert_eq!((first.run, first.step, first.field), (2, 1, "reward"));
    assert!(p.verify_parity(text.as_bytes(), Some(5)).is_err());
}

#[test]
fn parity_rejects_empty_oversize_or_ambiguous_records() {
    let p = World::builder(ENV).compile().unwrap();
    for bytes in [
        b"".as_slice(),
        b"\n",
        br#"{"seed":1,"initial":1,"steps":[]}"#,
        br#"{"seed":1,"seed":2,"initial":2,"steps":[]}"#,
    ] {
        assert!(p.verify_parity(bytes, None).is_err());
    }
    let long = vec![b' '; wasmer_world::MAX_EPISODE_BYTES as usize + 1];
    assert!(matches!(
        p.verify_parity(long.as_slice(), None),
        Err(Error::Record { run: 1, .. })
    ));
}

#[test]
fn inspect_growth_global_changes_and_rewind() {
    let mut w = program().create();
    let start = w.snapshot();
    assert!(w.diff(&start).unwrap().is_identical());
    call(&mut w, "step", 4);
    call(&mut w, "grow", 1);
    let changed = w.diff(&start).unwrap();
    assert!(!changed.is_identical());
    assert_eq!(changed.state.memory.dirty_4k_chunks, 1);
    assert_eq!(changed.state.memory.used_pages_after.pages(), 2);
    assert!(!changed.state.changed_globals.is_empty());
    let end = w.snapshot();
    w.rewind(&start).unwrap();
    assert_eq!(w.diff(&end).unwrap().state.memory.zeroed_4k_chunks, 1);
    assert!(w.diff(&start).unwrap().is_identical());
    assert!(matches!(
        program().create().diff(&start),
        Err(Error::ForeignSnapshot)
    ));
}

#[test]
fn episode_position_is_part_of_a_diff_even_when_guest_state_repeats() {
    let mut w = World::create(ENV).unwrap();
    w.step(0).unwrap();
    let before = w.snapshot();
    w.step(0).unwrap();
    let change = w.diff(&before).unwrap();
    assert!(change.state.is_identical());
    assert!(!change.is_identical());
    assert_eq!(change.episode_before, (1, false));
    assert_eq!(change.episode_after, (2, false));
    let saved = w.snapshot();
    assert!(w.step(-1).is_err());
    assert!(w.diff(&saved).unwrap().is_identical());
}

#[test]
fn agent_limits_are_shared_across_branches_and_cannot_be_rewound() {
    use wasmer_world::AgentBudget;
    let mut w = World::create(ENV).unwrap();
    let budget = AgentBudget::new(10_000, 3);
    w.attach_budget(budget.clone()).unwrap();
    assert!(w.attach_budget(AgentBudget::new(100, 7)).is_err());
    let base = w.snapshot();
    w.reset_episode(21).unwrap();
    let mut child = w.fork();
    child.step(1).unwrap();
    w.rewind(&base).unwrap();
    w.reset();
    let (left, calls) = budget.remaining().unwrap();
    assert!(left < 10_000 && left > 0);
    assert_eq!(calls, 1);
    w.step(1).unwrap();
    assert!(matches!(child.step(1), Err(Error::Budget(_))));
    assert_eq!(child.episode(), (1, false));
    assert_eq!(budget.remaining().unwrap().1, 0);
}

#[test]
fn charge_fuel_on_guest_failure_and_skip_rejected_arguments() {
    use wasmer_world::AgentBudget;
    let mut w = program().create();
    let budget = AgentBudget::new(1010, 3);
    w.attach_budget(budget.clone()).unwrap();
    assert!(matches!(w.call("step", &[]), Err(Error::Signature)));
    assert_eq!(budget.remaining().unwrap(), (1010, 3));
    let before = w.snapshot();
    assert!(matches!(w.call("trap", &[]), Err(Error::Trap(_))));
    assert_eq!(budget.remaining().unwrap(), (10, 2));
    assert!(matches!(w.call("spin", &[]), Err(Error::Exhausted)));
    assert_eq!(budget.remaining().unwrap(), (0, 1));
    assert!(matches!(w.call("spin", &[]), Err(Error::Budget(_))));
    assert!(w.diff(&before).unwrap().is_identical());
}

#[test]
fn concurrent_agent_branches_cannot_spend_the_same_call() {
    use wasmer_world::AgentBudget;
    let mut w = World::create(ENV).unwrap();
    let budget = AgentBudget::new(10_000, 1);
    w.attach_budget(budget.clone()).unwrap();
    let barrier = std::sync::Barrier::new(8);
    let succeeded: usize = std::thread::scope(|scope| {
        let handles = (0..8)
            .map(|_| {
                scope.spawn(|| {
                    let mut child = w.fork();
                    barrier.wait();
                    usize::from(child.step(1).is_ok())
                })
            })
            .collect::<Vec<_>>();
        handles.into_iter().map(|h| h.join().unwrap()).sum()
    });
    assert_eq!(succeeded, 1);
    assert_eq!(budget.remaining().unwrap().1, 0);
}

#[test]
fn native_metering_preserves_guest_state_and_cost() {
    use wasmer_world::AgentBudget;
    let mut w = program().create();
    let b = AgentBudget::new(3000, 3);
    w.attach_budget(b.clone()).unwrap();
    let original = w.snapshot();
    assert_eq!(call(&mut w, "read", 0), 0);
    assert!(w.diff(&original).unwrap().is_identical());
    let after = b.remaining().unwrap().0;
    assert!(after < 3000);
    w.rewind(&original).unwrap();
    assert_eq!(call(&mut w, "read", 0), 0);
    assert_eq!(3000 - after, after - b.remaining().unwrap().0);
    call(&mut w, "step", 3);
    assert_eq!(w.diff(&original).unwrap().state.changed_globals.len(), 1);
}

#[test]
fn resource_config_rejects_unsupported_bounds() {
    use std::time::Duration;
    assert!(matches!(
        World::builder(SOURCE).timeout(Duration::ZERO).compile(),
        Err(Error::Config(_))
    ));
    assert!(matches!(
        World::builder(SOURCE).fuel(u64::MAX).compile(),
        Err(Error::Config(_))
    ));
}

#[cfg(unix)]
#[test]
fn deadline_discards_writes_then_reuses_the_same_store() {
    use std::time::{Duration, Instant};
    use wasmer_world::AgentBudget;
    const FUEL: u64 = 50_000_000_000;
    let mut w = World::builder(SOURCE)
        .timeout(Duration::from_millis(25))
        .fuel(FUEL)
        .create()
        .unwrap();
    let b = AgentBudget::new(FUEL * 4, 10);
    w.attach_budget(b.clone()).unwrap();
    for _ in 0..3 {
        let before = w.snapshot();
        let fuel = b.remaining().unwrap().0;
        let now = Instant::now();
        assert!(matches!(w.call("spin", &[]), Err(Error::Timeout)));
        assert!(now.elapsed() < Duration::from_secs(5));
        assert!(w.diff(&before).unwrap().is_identical());
        assert_eq!(b.remaining().unwrap().0, fuel - FUEL);
        assert_eq!(call(&mut w, "read", 0), 0);
    }
    assert_eq!(call(&mut w, "step", 2), 3);
}

#[cfg(unix)]
#[test]
fn disarmed_deadlines_do_not_cancel_the_next_call() {
    use std::time::Duration;
    let mut w = World::builder(SOURCE)
        .timeout(Duration::from_millis(30))
        .create()
        .unwrap();
    for i in 0..1000 {
        assert_eq!(call(&mut w, "read", 0), 0);
        if i % 250 == 0 {
            std::thread::sleep(Duration::from_millis(35));
        }
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    w.save(file.path()).unwrap();
    let mut other = World::builder(SOURCE)
        .timeout(Duration::from_millis(31))
        .create()
        .unwrap();
    assert!(matches!(
        other.restore(file.path()),
        Err(Error::Checkpoint(_))
    ));
}

#[cfg(unix)]
#[test]
fn call_until_rejects_late_work_without_spending_or_mutating() -> Result<(), Error> {
    use std::time::{Duration, Instant};
    use wasmer_world::AgentBudget;

    let mut untimed = World::create(SOURCE)?;
    let later = Instant::now() + Duration::from_secs(5);
    assert!(matches!(
        untimed.call_until("spin", &[], later),
        Err(Error::Config(_))
    ));
    let mut w = World::builder(SOURCE)
        .timeout(Duration::from_secs(2))
        .create()?;
    let credits = AgentBudget::new(100_000, 5);
    w.attach_budget(credits.clone())?;
    let image = w.snapshot();
    let expired = Instant::now();
    assert!(matches!(
        w.call_until("step", &[Value::I32(5)], expired),
        Err(Error::Timeout)
    ));
    assert_eq!(credits.remaining()?, (100_000, 5));
    assert!(w.diff(&image)?.is_identical());
    assert_eq!(call(&mut w, "step", 5), 6);
    Ok(())
}

#[cfg(unix)]
#[test]
fn call_until_rearms_earlier_and_preserves_the_configured_ceiling() -> Result<(), Error> {
    use std::time::{Duration, Instant};
    const FUEL: u64 = 50_000_000_000;
    let short = Duration::from_millis(30);
    let long = Duration::from_secs(5);
    for (limit, requested) in [(long, short), (short, long)] {
        let mut world = World::builder(SOURCE).fuel(FUEL).timeout(limit).create()?;
        assert_eq!(call(&mut world, "step", 2), 3);
        let image = world.snapshot();
        let started = Instant::now();
        assert!(matches!(
            world.call_until("spin", &[], started + requested),
            Err(Error::Timeout)
        ));
        assert!(started.elapsed() < long / 2);
        assert!(world.diff(&image)?.is_identical());
        let next = world.call_until("step", &[Value::I32(4)], Instant::now() + long)?;
        assert!(matches!(&*next, [Value::I32(8)]));
        assert_eq!(call(&mut world, "read", 0), 6);
    }
    Ok(())
}
