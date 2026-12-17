use super::*;
use crate::{Cranelift, Engine, EngineBuilder};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant},
};

fn test_store() -> Store {
    let engine: Engine = EngineBuilder::new(Cranelift::default()).into();
    Store::new(engine)
}

fn message(i: u64) -> Message {
    Message { id: i, data: !i }
}

#[test]
fn capacity_errors_saturation_and_port_ownership() -> Result<(), Error> {
    let mut store = test_store();
    let mut other = Store::new(store.engine().clone());
    for bad in [0, 1, 3, 2049, 4096, usize::MAX] {
        assert!(SharedRing::new(&mut store, bad).is_err());
    }
    for cap in [2, 16, 2048] {
        let ring = SharedRing::new(&mut store, cap)?;
        let sender = ring.attach(&mut store)?;
        let reader = ring.attach(&mut other)?;
        assert!(sender.try_push(&mut other, message(0)).is_err());
        assert!(reader.try_pop(&mut store).is_err());
        for _ in 0..3 {
            assert!(reader.try_pop(&mut other)?.is_none());
            for n in 0..cap {
                assert!(sender.try_push(&mut store, message(n as u64))?);
            }
            assert!(!sender.try_push(&mut store, message(u64::MAX))?);
            for n in 0..cap {
                assert_eq!(reader.try_pop(&mut other)?, Some(message(n as u64)));
            }
        }
    }
    Ok(())
}

#[test]
fn real_guest_sees_only_its_granted_function() -> Result<(), Error> {
    let mut origin = test_store();
    let source = SharedRing::new(&mut origin, 2)?;
    let isolated = SharedRing::new(&mut origin, 2)?;
    let host = source.attach(&mut origin)?;
    assert!(host.try_push(&mut origin, message(u64::MAX))?);
    let mut worker = Store::new(origin.engine().clone());
    drop(origin);
    let port = source.attach(&mut worker)?;
    let grants = imports! {"inbox" => { "receive" => port.receiver().clone() }};
    let consumer = Module::new(
        &worker,
        r#"(module
        (import "inbox" "receive" (func $receive (result i32 i64 i64)))
        (func (export "read") (result i32 i64 i64) call $receive))"#,
    )
    .map_err(state)?;
    let instance = Instance::new(&mut worker, &consumer, &grants).map_err(state)?;
    let read = instance
        .exports
        .get_typed_function::<(), (i32, i64, i64)>(&worker, "read")
        .map_err(state)?;
    assert_eq!(read.call(&mut worker).map_err(state)?, (1, -1, 0));
    assert_eq!(read.call(&mut worker).map_err(state)?, (0, 0, 0));
    let sender = Module::new(
        &worker,
        r#"(module
        (import "inbox" "send" (func $send (param i64 i64) (result i32)))
        (func (export "write") (result i32) i64.const 0 i64.const -1 call $send))"#,
    )
    .map_err(state)?;
    assert!(Instance::new(&mut worker, &sender, &grants).is_err());
    let write = imports! {"inbox" => { "send" => port.sender().clone() }};
    let client = Instance::new(&mut worker, &sender, &write).map_err(state)?;
    let send = client
        .exports
        .get_typed_function::<(), i32>(&worker, "write")
        .map_err(state)?;
    assert_eq!(send.call(&mut worker).map_err(state)?, 1);
    assert!(
        isolated
            .attach(&mut worker)?
            .try_pop(&mut worker)?
            .is_none()
    );
    assert_eq!(port.try_pop(&mut worker)?, Some(message(0)));
    Ok(())
}

#[test]
fn independent_stores_exchange_each_pair_once() -> Result<(), Error> {
    const N: usize = 512;
    const WRITERS: usize = 3;
    let mut origin = test_store();
    let ring = SharedRing::new(&mut origin, 8)?;
    let remaining = AtomicUsize::new(WRITERS * N);
    let until = Instant::now() + Duration::from_secs(45);
    thread::scope(|scope| -> Result<(), Error> {
        let mut jobs = Vec::new();
        for index in 0..WRITERS + 2 {
            let engine = origin.engine().clone();
            let shared = &ring;
            let left = &remaining;
            jobs.push(scope.spawn(move || -> Result<Vec<Message>, Error> {
                let mut store = Store::new(engine);
                let port = shared.attach(&mut store)?;
                let mut received = Vec::new();
                if index < WRITERS {
                    for i in 0..N {
                        let item = message((index * N + i) as u64);
                        while !port.try_push(&mut store, item)? {
                            assert!(Instant::now() < until, "stalled producer");
                            thread::yield_now();
                        }
                    }
                } else {
                    while left.load(Ordering::Relaxed) > 0 {
                        if let Some(msg) = port.try_pop(&mut store)? {
                            assert!(left.fetch_sub(1, Ordering::Relaxed) > 0);
                            received.push(msg);
                        } else {
                            assert!(Instant::now() < until, "stalled consumer");
                            thread::yield_now();
                        }
                    }
                }
                Ok(received)
            }));
        }
        let mut all = Vec::new();
        for job in jobs {
            all.extend(job.join().expect("channel worker")?);
        }
        all.sort_unstable_by_key(|msg| msg.id);
        assert!(all.into_iter().eq((0..(N * WRITERS) as u64).map(message)));
        assert!(ring.attach(&mut origin)?.try_pop(&mut origin)?.is_none());
        Ok(())
    })
}

#[cfg(target_os = "macos")]
mod measure;
