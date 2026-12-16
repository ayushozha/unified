//! Recursive and wide state checks on the same complete Python image.
use super::{INIT_BOOK, PooledPythonWorld, ThreadWorldPool, exec, initialized};
use crate::query_process_memory_bytes as memory;
use serde_json::json;
use std::time::Instant;

fn root() -> (ThreadWorldPool, PooledPythonWorld) {
    let (mut pool, mut world) = initialized();
    for code in [
        include_str!("../../../chronolab_ledger.py"),
        INIT_BOOK,
        include_str!("../../../branch_probe.py"),
    ] {
        exec(&mut pool, &mut world, code);
    }
    (pool, world)
}

fn digest(pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld) -> String {
    let value = exec(pool, world, "branch_state(book,s)");
    assert_eq!(value.len(), 64, "{value}");
    assert!(value.bytes().all(|x| x.is_ascii_hexdigit()));
    value
}

fn update(pool: &mut ThreadWorldPool, world: &mut PooledPythonWorld, n: usize) {
    exec(pool, world, &format!("expand(book,s,{n})"));
}

fn live(pool: &mut ThreadWorldPool) -> (usize, usize, u32) {
    pool.store.reclaim();
    let stats = pool.store.object_stats();
    (
        stats.live_instances,
        stats.total_live_objects(),
        stats.table_elements_used,
    )
}

#[test]
#[ignore = "requires the full pinned ChronoLab wheel mount"]
fn recursive() {
    let (mut pool, mut current) = root();
    let first = digest(&mut pool, &mut current);
    let baseline = live(&mut pool);
    for depth in [8, 12, 16] {
        let start = memory();
        let mut save = Vec::with_capacity(depth);
        let mut fork = Vec::with_capacity(depth);
        let mut rewind = Vec::with_capacity(depth);
        let mut path = Vec::with_capacity(depth);
        let mut digests = vec![first.clone()];
        for level in 1..=depth {
            let timer = Instant::now();
            let before = pool.snapshot_multi_instance(&current);
            save.push(timer.elapsed().as_nanos());
            let timer = Instant::now();
            let mut child = pool.fork_multi_instance_world(&before, 0);
            fork.push(timer.elapsed().as_nanos());
            update(&mut pool, &mut child, level);
            let after = digest(&mut pool, &mut child);
            assert!(!digests.contains(&after));
            digests.push(after);
            path.push((current, before));
            current = child;
        }
        let deepest = memory();
        for (idx, (mut parent, snap)) in path.into_iter().enumerate().rev() {
            assert_eq!(
                digest(&mut pool, &mut parent),
                digests[idx],
                "saved parent {idx}"
            );
            let timer = Instant::now();
            pool.rewind_multi_instance(&mut current, &snap);
            rewind.push(timer.elapsed().as_nanos());
            assert_eq!(
                digest(&mut pool, &mut current),
                digests[idx],
                "rewind {idx}"
            );
            update(&mut pool, &mut current, idx + 1);
            assert_eq!(
                digest(&mut pool, &mut current),
                digests[idx + 1],
                "next batch {idx}"
            );
            // Probe the restored parent savepoint on a disposable descendant.
            if idx > 0 {
                exec(
                    &mut pool,
                    &mut current,
                    &format!(
                        "book.db.execute('ROLLBACK TO turn_{idx}')\nassert book.db.execute('SELECT MAX(turn) FROM model_registry').fetchone()[0]=={idx}"
                    ),
                );
            }
            current = parent;
        }
        assert_eq!(digest(&mut pool, &mut current), first);
        let timer = Instant::now();
        assert_eq!(live(&mut pool), baseline);
        let reclaim = timer.elapsed().as_nanos();
        println!(
            "NESTED {}",
            json!({"depth":depth,"start":start,"reclaim_ns":reclaim,"parent_live":baseline,"reclaimed":memory(),"deepest":deepest,"digests":digests,"restored":depth,"replayed":depth,"save_ns":save,"fork_ns":fork,"rewind_ns":rewind})
        );
    }
}

#[test]
#[ignore = "run with benchmarks/wlk/chrono_density.py"]
fn measure_fitted() -> Result<(), &'static str> {
    use std::collections::HashSet;

    let count = std::env::var("UNIFIED_FITTED_BRANCHES")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|n| (1..=256).contains(n))
        .ok_or("choose 1 to 256 branches")?;
    let max_delta = std::env::var("UNIFIED_FITTED_BYTES")
        .ok()
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|n| *n > 0)
        .ok_or("choose a positive memory allowance")?;
    let start = memory();
    let timer = Instant::now();
    let (mut pool, mut parent) = root();
    let expected = digest(&mut pool, &mut parent);
    let snap = pool.snapshot_multi_instance(&parent);
    let extensions = parent.side_instances.len();
    let baseline = live(&mut pool);
    let setup = timer.elapsed().as_nanos();
    let base = memory();
    let check = || {
        let (physical, rss) = memory();
        if physical == 0
            || rss == 0
            || physical
                .saturating_sub(base.0)
                .max(rss.saturating_sub(base.1))
                >= max_delta
        {
            return Err("incomplete measurement or memory allowance reached");
        }
        Ok((physical, rss))
    };
    let mut branches = Vec::with_capacity(count);
    let mut fork = Vec::with_capacity(count);
    let mut clean = Vec::with_capacity(count);
    let mut dirty = Vec::with_capacity(count);
    let mut steps = Vec::with_capacity(count);
    let mut snapshots = Vec::with_capacity(count);
    for _ in 0..count {
        check()?;
        let timer = Instant::now();
        let branch = pool.fork_multi_instance_world(&snap, 0);
        fork.push(timer.elapsed().as_nanos());
        branches.push(branch);
    }
    let standby = check()?;
    for branch in &mut branches {
        let timer = Instant::now();
        pool.rewind_multi_instance(branch, &snap);
        clean.push(timer.elapsed().as_nanos());
        assert_eq!(digest(&mut pool, branch), expected);
        check()?;
    }
    let verified = check()?;
    let mut changed = HashSet::with_capacity(count);
    for (i, branch) in branches.iter_mut().enumerate() {
        let timer = Instant::now();
        update(&mut pool, branch, i + 1);
        steps.push(timer.elapsed().as_nanos());
        let live = digest(&mut pool, branch);
        assert_ne!(live, expected);
        assert!(changed.insert(live.clone()));
        snapshots.push(live);
        check()?;
    }
    let active = check()?;
    for (branch, saved) in branches.iter_mut().zip(snapshots) {
        assert_eq!(digest(&mut pool, branch), saved);
        let timer = Instant::now();
        pool.rewind_multi_instance(branch, &snap);
        dirty.push(timer.elapsed().as_nanos());
        assert_eq!(digest(&mut pool, branch), expected);
    }
    assert_eq!(digest(&mut pool, &mut parent), expected);
    let restored = check()?;
    let timer = Instant::now();
    drop(branches);
    let released = memory();
    assert_eq!(live(&mut pool), baseline);
    let reclaim = timer.elapsed().as_nanos();
    let reclaimed = memory();
    assert_eq!(digest(&mut pool, &mut parent), expected);
    println!(
        "FITTED {}",
        json!({
            "n":count,"extensions":extensions,"setup_ns":setup,"base_sha256":expected,
            "distinct":changed.len(),"start":start,"base":base,"standby":standby,
            "verified":verified,"active":active,"restored":restored,"released":released,
            "reclaim_ns":reclaim,"parent_live":baseline,"reclaimed":reclaimed,
            "fork_ns":fork,"clean_ns":clean,"dirty_ns":dirty,"step_ns":steps
        })
    );
    Ok(())
}
