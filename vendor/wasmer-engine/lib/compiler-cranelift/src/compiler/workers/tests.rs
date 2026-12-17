use super::super::{Cranelift, CraneliftCompiler};
use super::*;
use std::{num::NonZeroUsize, sync::Barrier, thread};

fn compiler(width: usize) -> CraneliftCompiler {
    let mut config = Cranelift::default();
    config.num_threads(NonZeroUsize::new(width).unwrap());
    CraneliftCompiler::new(config)
}

#[test]
fn idle_compiler_starts_no_workers() {
    let c = compiler(2);
    assert!(c.workers.get().is_none());
    let pool = c.worker_pool().unwrap();
    assert_eq!(pool.current_num_threads(), 2);
    assert!(std::ptr::eq(pool, c.worker_pool().unwrap()));
    let other = compiler(2);
    assert!(std::ptr::eq(pool, other.worker_pool().unwrap()));
    let narrow = compiler(1);
    assert!(!std::ptr::eq(pool, narrow.worker_pool().unwrap()));
    assert_eq!(narrow.worker_pool().unwrap().current_num_threads(), 1);
}

#[test]
fn only_live_owners_hold_workers() {
    // A private index avoids depending on other tests dropping their compilers.
    let pools = WorkerPools::default();
    let width = NonZeroUsize::new(2).unwrap();
    let first = pools.acquire(width).unwrap();
    let observed = Arc::downgrade(&first);
    let second = pools.acquire(width).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    drop(first);
    assert!(observed.upgrade().is_some());
    drop(second);
    assert!(observed.upgrade().is_none());
    let fresh = pools.acquire(width).unwrap();
    assert!(!observed.ptr_eq(&Arc::downgrade(&fresh)));
    assert_eq!(fresh.install(rayon::current_num_threads), width.get());
}

#[test]
fn simultaneous_start_and_nested_work_use_one_pool() {
    let owners = [compiler(2), compiler(2)];
    let start = Barrier::new(8);
    thread::scope(|s| {
        for i in 0..8 {
            let (start, owners) = (&start, &owners);
            s.spawn(move || {
                start.wait();
                let pool = owners[i % 2].worker_pool().unwrap();
                let nested = pool.install(|| {
                    let other = owners[1 - i % 2].worker_pool().unwrap();
                    assert!(std::ptr::eq(pool, other));
                    other.install(|| rayon::join(|| i * 3, || i + 1))
                });
                assert_eq!(nested, (i * 3, i + 1));
            });
        }
    });
}
