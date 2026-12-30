use super::*;
use crate::admission::memory_counters;
use crossbeam_queue::ArrayQueue;
use sha2::{Digest, Sha256};
use std::sync::Arc;

const SEND: &str = r#"(module
  (import "channel" "push" (func $push (param i64 i64) (result i32)))
  (func (export "batch") (param $id i64) (param $end i64) (result i64)
    (loop $more
      (if (i32.eqz (call $push (local.get $id) (i64.xor (local.get $id) (i64.const -1))))
        (then unreachable))
      (local.set $id (i64.add (local.get $id) (i64.const 1)))
      (br_if $more (i64.lt_u (local.get $id) (local.get $end))))
    (local.get $id)))"#;

const RECEIVE: &str = r#"(module
  (import "channel" "pop" (func $pop (result i32 i64 i64)))
  (func (export "batch") (param $id i64) (param $end i64) (result i64)
    (loop $more
      (call $pop)
      (i64.xor (i64.const -1))
      (i64.ne (local.get $id))
      (if (then unreachable))
      (i64.ne (local.get $id))
      (if (then unreachable))
      (if (i32.eqz) (then unreachable))
      (local.set $id (i64.add (local.get $id) (i64.const 1)))
      (br_if $more (i64.lt_u (local.get $id) (local.get $end))))
    (local.get $id)))"#;

fn client(
    store: &mut Store,
    src: &str,
    name: &str,
    endpoint: Function,
) -> Result<TypedFunction<(i64, i64), i64>, Error> {
    let module = Module::new(&*store, src).map_err(state)?;
    let mut imports = wasmer::Imports::new();
    imports.define("channel", name, endpoint);
    let instance = Instance::new(store, &module, &imports).map_err(state)?;
    instance
        .exports
        .get_typed_function(&*store, "batch")
        .map_err(state)
}

#[test]
#[ignore = "run with benchmarks/wlk/shared_events.py"]
fn send_receive() -> Result<(), Error> {
    const WIDTH: usize = 32;
    const BATCHES: i64 = 10_001;
    let shared = std::env::var_os("WORLD_SHARED_RING").is_some();
    let start = memory_counters()?;
    let setup = Instant::now();
    let mut from = test_store();
    let mut to = Store::new(from.engine().clone());
    let (push, pop) = if shared {
        let ring = SharedRing::new(&mut from, WIDTH)?;
        let a = ring.attach(&mut from)?;
        let b = ring.attach(&mut to)?;
        (a.sender().clone(), b.receiver().clone())
    } else {
        let q = Arc::new(ArrayQueue::new(WIDTH));
        let r = Arc::clone(&q);
        (
            Function::new_typed(&mut from, move |id: i64, data: i64| {
                i32::from(q.push((id, data)).is_ok())
            }),
            Function::new_typed(&mut to, move || {
                r.pop().map_or((0_i32, 0_i64, 0_i64), |(id, v)| (1, id, v))
            }),
        )
    };
    let producer = client(&mut from, SEND, "push", push)?;
    let consumer = client(&mut to, RECEIVE, "pop", pop)?;
    let setup_ns = setup.elapsed().as_nanos();
    let mut times = Vec::with_capacity(BATCHES as usize);
    let mut digest = Sha256::new();
    let begin = Instant::now();
    for i in 0..BATCHES {
        let base = i * WIDTH as i64;
        let next = base + WIDTH as i64;
        let tick = Instant::now();
        let sent = producer.call(&mut from, base, next).map_err(state)?;
        let received = consumer.call(&mut to, base, next).map_err(state)?;
        times.push(tick.elapsed().as_nanos());
        assert_eq!((sent, received), (next, next));
        digest.update(received.to_le_bytes());
    }
    let elapsed_ns = begin.elapsed().as_nanos();
    let live = memory_counters()?;
    let sha256: [u8; 32] = digest.finalize().into();
    println!(
        "WLK_RESULT {}",
        serde_json::json!({
            "shared":shared,"width":WIDTH,"setup_ns":setup_ns,"cold":times[0],
            "warm":&times[1..],"elapsed_ns":elapsed_ns,"sha256":sha256,"start":start,"live":live
        })
    );
    Ok(())
}
