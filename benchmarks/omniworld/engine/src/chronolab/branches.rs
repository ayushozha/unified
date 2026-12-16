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

#[test]
#[ignore = "requires the full pinned ChronoLab wheel mount"]
fn recursive() {
    let (mut pool, mut current) = root();
    let first = digest(&mut pool, &mut current);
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
        println!(
            "NESTED {}",
            json!({"depth":depth,"start":start,"deepest":deepest,"digests":digests,"restored":depth,"replayed":depth,"save_ns":save,"fork_ns":fork,"rewind_ns":rewind})
        );
    }
}
