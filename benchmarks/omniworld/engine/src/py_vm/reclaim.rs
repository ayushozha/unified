//! Recycle complete interpreters, including dynamically imported extension functions.
use super::{PooledPythonWorld, ThreadWorldPool};

fn run(pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld, source: &str) -> String {
    let (status, report) = pool.try_exec_python(world, source).expect("guest returned");
    assert_eq!(status, 0, "{report}");
    report.trim().to_owned()
}

fn setup() -> (ThreadWorldPool, PooledPythonWorld) {
    let (mut pool, mut world) = crate::test_world::with_wheels(Some("chronolab-wheels"));
    run(&mut pool, &mut world, include_str!("../../../chronolab.py"));
    run(&mut pool, &mut world, "s=open_stream(13)");
    pool.store.reclaim();
    (pool, world)
}

fn bindings(
    world: &PooledPythonWorld,
) -> Vec<std::sync::Arc<std::sync::Mutex<Option<super::Function>>>> {
    let handles = world.ctx_data.dylink_handles.lock().expect("handle lock");
    let group = handles.as_ref().expect("loaded");
    assert_eq!(group.side_weak_cells.len(), world.side_instances.len());
    let cells: Vec<_> = group.side_weak_cells.iter().flatten().cloned().collect();
    assert!(!cells.is_empty());
    assert!(
        cells
            .iter()
            .all(|cell| cell.lock().expect("complete").is_some())
    );
    cells
}

fn occupancy(pool: &ThreadWorldPool) -> [usize; 10] {
    let s = pool.store.object_stats();
    [
        s.live_instances,
        s.live_memories,
        s.live_tables,
        s.live_globals,
        s.live_functions,
        s.live_tags,
        s.live_function_environments,
        s.live_extern_objs,
        s.live_exceptions,
        s.table_elements_used as usize,
    ]
}

#[test]
#[ignore = "requires verified fitted model wheels"]
fn recycle() {
    let (mut pool, mut parent) = setup();
    // Initial fingerprinting lazily resolves additional Python symbols.
    let initial = run(&mut pool, &mut parent, "state_json(s)");
    pool.store.reclaim();
    let snap = pool.snapshot_multi_instance(&parent);
    let before = occupancy(&pool);
    println!("parent {before:?}");
    let mut expected = None;
    let mut capacity = None;
    for i in 0..5 {
        let start = std::time::Instant::now();
        let mut child = pool.fork_multi_instance_world(&snap, 0);
        let fork = start.elapsed();
        run(&mut pool, &mut child, "assert 0<s.advance(True)<BATCH");
        let result = run(&mut pool, &mut child, "state_json(s)");
        assert_ne!(initial, result);
        assert_eq!(&result, expected.get_or_insert_with(|| result.clone()));
        let cells: Vec<_> = bindings(&child)
            .iter()
            .map(std::sync::Arc::downgrade)
            .collect();
        let live = occupancy(&pool);
        assert_eq!(live[0], before[0] * 2);
        let start = std::time::Instant::now();
        drop(child);
        let freed = pool.store.reclaim();
        assert!(freed > 0);
        println!(
            "cycle {i} fork {fork:?} release {:?} freed {freed} instances {} -> {} bindings {}",
            start.elapsed(),
            live[0],
            occupancy(&pool)[0],
            cells.len()
        );
        assert!(cells.iter().all(|cell| cell.upgrade().is_none()));
        assert_eq!(occupancy(&pool), before);
        let slots = pool.store.object_stats().total_capacity_slots();
        assert_eq!(slots, *capacity.get_or_insert(slots));
        assert_eq!(run(&mut pool, &mut parent, "state_json(s)"), initial);
    }
    run(&mut pool, &mut parent, "s.advance(True)");
    assert_eq!(Some(run(&mut pool, &mut parent, "state_json(s)")), expected);
    drop(parent);
    pool.store.reclaim();
    let done = pool.store.object_stats();
    assert_eq!(done.live_instances, 0);
    assert_eq!(done.live_memories, 0);
    assert_eq!(done.live_tables, 0);
    assert_eq!(done.table_elements_used, 0);
}

#[test]
#[ignore = "requires verified fitted model wheels"]
fn measure_reuse() -> Result<(), &'static str> {
    use super::{Global, Value};
    use crate::query_process_memory_bytes as memory;
    use sha2::{Digest, Sha256};
    use std::time::Instant;

    let retain = match std::env::var("UNIFIED_MODE").as_deref() {
        Ok("retained") => true,
        Ok("released") => false,
        _ => return Err("choose retained or released"),
    };
    let start = memory();
    let begin = Instant::now();
    let (mut pool, mut parent) = setup();
    let before = occupancy(&pool);
    let snap = pool.snapshot_multi_instance(&parent);
    let mut child = pool.fork_multi_instance_world(&snap, 0);
    run(&mut pool, &mut child, "s.advance(True)");
    let expected = run(&mut pool, &mut child, "state_json(s)");
    // Keep just the former callback roots alive in the control. The engine
    // must still protect a world when a real owner holds its functions.
    let owner = retain.then(|| bindings(&child));
    drop(child);
    pool.store.reclaim();
    let now = occupancy(&pool);
    assert_eq!(now[0], before[0] * if retain { 2 } else { 1 });
    assert_eq!(now[9], before[9] * if retain { 2 } else { 1 });
    let setup = begin.elapsed().as_nanos();
    let mut samples = Vec::new();
    let mut digest = Sha256::new();
    for i in 0..257 {
        let begin = Instant::now();
        let global = Global::new(&mut pool.store, Value::I32(i)).expect("import");
        let value = global.get(&mut pool.store);
        drop(global);
        samples.push(begin.elapsed().as_nanos());
        assert_eq!(value, Value::I32(i));
        digest.update(i.to_le_bytes());
    }
    let live = memory();
    drop(owner);
    pool.store.reclaim();
    assert_eq!(occupancy(&pool), before);
    run(&mut pool, &mut parent, "s.advance(True)");
    assert_eq!(run(&mut pool, &mut parent, "state_json(s)"), expected);
    digest.update(expected);
    let sha = format!("{:x}", digest.finalize());
    println!(
        "OMNI_RESULT {}",
        serde_json::json!([start, live, setup, samples, sha])
    );
    Ok(())
}
