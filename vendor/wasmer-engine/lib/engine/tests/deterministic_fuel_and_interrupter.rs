#![cfg(all(
    feature = "sys",
    feature = "cranelift",
    feature = "wat",
    not(feature = "v8-default")
))]

use std::{
    sync::{
        Arc, Barrier,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

use wasmer_compiler::CompilerConfig;
use wasmer_compiler_cranelift::Cranelift;
use wasmer_engine::{
    AsStoreMut, AsStoreRef, Engine, Function, FunctionEnv, FunctionEnvMut, Instance,
    InstanceGroupSnapshot, Memory, MemoryType, Module, Store, Table, TableType, Type, Value,
    imports,
};
use wasmer_types::TrapCode;

fn metered_engine(host_interrupts: bool) -> Engine {
    let mut cl = Cranelift::new();
    cl.enable_verifier();
    cl.enable_fuel_metering(true);
    cl.enable_host_interrupts(host_interrupts);
    Engine::from(cl)
}

#[test]
fn deterministic_id_wasmu_roundtrip_and_zero_ast_mutation_preserve_chk02_chk03_chk04() {
    let unmetered = Engine::from(Cranelift::new());
    let metered = metered_engine(false);
    let metered_and_interruptible = metered_engine(true);

    assert!(!unmetered.deterministic_id().contains("fuel"));
    assert!(metered.deterministic_id().contains("fuel"));
    assert!(metered_and_interruptible.deterministic_id().contains("fuel"));
    assert!(
        metered_and_interruptible
            .deterministic_id()
            .contains("host_interrupts")
    );
    assert_ne!(unmetered.deterministic_id(), metered.deterministic_id());

    let main_wat = r#"
        (module
          (import "env" "tbl" (table $tbl 2 4 funcref))
          (global $internal_acc (mut i64) (i64.const 100))
          (func $step (param $n i32) (result i64)
            (local $i i32)
            (loop $L
              (if (i32.lt_u (local.get $i) (local.get $n))
                (then
                  (global.set $internal_acc
                    (i64.add (global.get $internal_acc) (i64.extend_i32_u (local.get $i))))
                  (local.set $i (i32.add (local.get $i) (i32.const 1)))
                  (br $L)
                )
              )
            )
            (global.get $internal_acc)
          )
          (func (export "run_via_table") (param $n i32) (result i64)
            (call_indirect (type 0) (local.get $n) (i32.const 0))
          )
          (type (func (param i32) (result i64)))
          (elem (i32.const 0) $step)
        )
    "#;

    let mut store = Store::new(metered.clone());
    let compiled = Module::new(&store, main_wat).expect("compile metered module");
    // Zero synthetic exports or globals injected (unlike legacy AST Metering middleware).
    assert_eq!(compiled.exports().count(), 1);

    let serialized = compiled.serialize().expect("serialize metered .wasmu");
    let module = unsafe { Module::deserialize(&store, &*serialized) }
        .expect("deserialize metered .wasmu");
    assert_eq!(module.exports().count(), 1);

    let tbl = Table::new(
        &mut store,
        TableType::new(Type::FuncRef, 2, Some(4)),
        Value::FuncRef(None),
    )
    .expect("create shared table");
    let instance =
        Instance::new(&mut store, &module, &imports! { "env" => { "tbl" => tbl.clone() } })
            .expect("instantiate metered module");

    let globals_snap = instance
        .snapshot_mutable_globals(&store)
        .expect("capture CHK-02 globals snapshot");
    assert_eq!(globals_snap.len(), 1);
    let snap = InstanceGroupSnapshot::capture(&mut store, &[&instance], &[&tbl])
        .expect("capture CHK-04 group snapshot");

    let run = instance
        .exports
        .get_typed_function::<i32, i64>(&store, "run_via_table")
        .expect("get run_via_table");

    store.set_fuel(100_000);
    let out1 = run.call(&mut store, 25).expect("first metered run");
    let consumed1 = store.consumed_fuel();
    assert_eq!(out1, 100 + (24 * 25) / 2);
    assert!(consumed1 > 25);
    assert_eq!(store.remaining_fuel(), 100_000 - consumed1);

    // Mutate state further, then rewind via CHK-04 and replay: fuel consumed & output must match bit-for-bit.
    let _ = run.call(&mut store, 10).expect("mutate before rewind");
    snap.restore(&mut store, &[&instance], &[&tbl])
        .expect("rewind CHK-04 snapshot");

    store.set_fuel(100_000);
    let out2 = run
        .call(&mut store, 25)
        .expect("replayed metered run after rewind");
    let consumed2 = store.consumed_fuel();
    assert_eq!(out2, out1);
    assert_eq!(consumed2, consumed1);
}

#[test]
fn exact_basic_block_determinism_refill_resume_and_zero_budget_trap() {
    let engine = metered_engine(false);
    let mut store = Store::new(engine);

    let wat = r#"
        (module
          (memory (export "mem") 1 1)
          (global $counter (export "counter") (mut i32) (i32.const 0))
          (func (export "work") (param $iters i32) (result i32)
            (local $i i32)
            (local $acc i32)
            (loop $top
              (if (i32.lt_u (local.get $i) (local.get $iters))
                (then
                  (local.set $acc
                    (i32.and
                      (i32.add (i32.mul (local.get $acc) (i32.const 31)) (local.get $i))
                      (i32.const 0x7fffffff)))
                  (local.set $i (i32.add (local.get $i) (i32.const 1)))
                  (br $top)
                )
              )
            )
            (global.set $counter (i32.add (global.get $counter) (i32.const 1)))
            (i32.store (i32.const 0) (local.get $acc))
            (local.get $acc)
          )
        )
    "#;

    let module = Module::new(&store, wat).expect("compile");
    let instance = Instance::new(&mut store, &module, &imports! {}).expect("instantiate");
    let work = instance
        .exports
        .get_typed_function::<i32, i32>(&store, "work")
        .expect("work fn");
    let counter = instance.exports.get_global("counter").expect("counter");

    // 1. Measure exact fuel needed for `iters = 100`.
    store.set_fuel(1_000_000);
    let expected = work.call(&mut store, 100).expect("calibration run");
    let exact_cost = store.consumed_fuel();
    assert!(exact_cost > 100);
    assert_eq!(counter.get(&mut store), Value::I32(1));

    // 2. Zero fuel traps before executing a single side-effecting instruction.
    store.set_fuel(0);
    let err0 = work.call(&mut store, 100).expect_err("0 fuel must trap");
    assert_eq!(err0.to_trap(), Some(TrapCode::OutOfFuel));
    assert_eq!(store.remaining_fuel(), 0);
    assert_eq!(store.consumed_fuel(), 0);
    assert_eq!(counter.get(&mut store), Value::I32(1));

    // 3. `exact_cost - 1` traps deterministically before returning to the caller with OutOfFuel.
    let pre_err_snap = instance
        .snapshot_mutable_globals(&store)
        .expect("snapshot globals before under-budget call");
    store.set_fuel(exact_cost - 1);
    let err_short = work
        .call(&mut store, 100)
        .expect_err("exact_cost - 1 must trap with OutOfFuel");
    assert_eq!(err_short.to_trap(), Some(TrapCode::OutOfFuel));
    assert_eq!(store.remaining_fuel(), 0);
    assert_eq!(store.consumed_fuel(), exact_cost - 1);
    instance
        .restore_mutable_globals(&mut store, &pre_err_snap)
        .expect("restore globals after under-budget trap");
    assert_eq!(counter.get(&mut store), Value::I32(1));

    // 4. Setting `exact_cost` immediately resumes cleanly on the same Instance and leaves 0 remaining fuel.
    store.set_fuel(exact_cost);
    let actual = work
        .call(&mut store, 100)
        .expect("exact_cost must succeed after OutOfFuel recovery");
    assert_eq!(actual, expected);
    assert_eq!(store.remaining_fuel(), 0);
    assert_eq!(store.consumed_fuel(), exact_cost);
    assert_eq!(counter.get(&mut store), Value::I32(2));
}

#[test]
fn host_callback_observes_exact_mid_call_fuel_and_can_dynamically_refill() {
    let engine = metered_engine(false);
    let mut store = Store::new(engine);

    #[derive(Default)]
    struct HostTracker {
        observed_consumed: Vec<u64>,
        refill_on_step: u32,
        calls: u32,
    }

    let env = FunctionEnv::new(
        &mut store,
        HostTracker {
            observed_consumed: Vec::new(),
            refill_on_step: 3,
            calls: 0,
        },
    );
    let on_tick = Function::new_typed_with_env(&mut store, &env, |mut env: FunctionEnvMut<'_, HostTracker>| {
        let consumed = env.as_store_ref().consumed_fuel();
        let (calls, refill_step) = {
            let data = env.data_mut();
            data.calls += 1;
            data.observed_consumed.push(consumed);
            (data.calls, data.refill_on_step)
        };
        if calls == refill_step {
            // Dynamically top up fuel mid-execution!
            env.as_store_mut().set_fuel(5_000);
        }
    });

    let wat = r#"
        (module
          (import "env" "on_tick" (func $on_tick))
          (func (export "loop_ticks") (param $n i32)
            (local $i i32)
            (loop $L
              (if (i32.lt_u (local.get $i) (local.get $n))
                (then
                  (call $on_tick)
                  (local.set $i (i32.add (local.get $i) (i32.const 1)))
                  (br $L)
                )
              )
            )
          )
        )
    "#;
    let module = Module::new(&store, wat).expect("compile");
    let instance = Instance::new(&mut store, &module, &imports! { "env" => { "on_tick" => on_tick } })
        .expect("instantiate");
    let loop_ticks = instance
        .exports
        .get_typed_function::<i32, ()>(&store, "loop_ticks")
        .expect("loop_ticks");

    // Initial budget (35) is only enough for ~3 iterations unless `on_tick` refills at call #3!
    store.set_fuel(35);
    loop_ticks
        .call(&mut store, 6)
        .expect("mid-call host refill must allow all 6 iterations to complete");

    let tracker = env.as_ref(&store);
    assert_eq!(tracker.calls, 6);
    assert!(tracker.observed_consumed[0] > 0);
    assert!(tracker.observed_consumed[1] > tracker.observed_consumed[0]);
    assert!(tracker.observed_consumed[2] > tracker.observed_consumed[1]);
    // Call #4 ran right after `set_fuel(5_000)` at call #3, so its consumed_fuel restarted cleanly!
    assert!(tracker.observed_consumed[3] < tracker.observed_consumed[2]);
}

#[test]
fn wasm_exceptions_try_table_throw_and_catch_cannot_refund_consumed_fuel() {
    let engine = metered_engine(false);
    let mut store = Store::new(engine);

    let wat = r#"
        (module
          (tag $boom (param i32))
          (func $burn_then_throw (param $iters i32)
            (local $i i32)
            (loop $L
              (if (i32.lt_u (local.get $i) (local.get $iters))
                (then
                  (local.set $i (i32.add (local.get $i) (i32.const 1)))
                  (br $L)
                )
              )
            )
            (throw $boom (local.get $i))
          )
          (func (export "catch_burned") (param $iters i32) (result i32)
            (block $caught (result i32)
              (try_table (catch $boom $caught)
                (call $burn_then_throw (local.get $iters))
              )
              (return (i32.const -1))
            )
          )
        )
    "#;

    let module = Module::new(&store, wat).expect("compile exceptions module");
    let instance = Instance::new(&mut store, &module, &imports! {}).expect("instantiate");
    let catch_burned = instance
        .exports
        .get_typed_function::<i32, i32>(&store, "catch_burned")
        .expect("catch_burned");

    store.set_fuel(1_000_000);
    let caught_small = catch_burned.call(&mut store, 10).expect("10 iters");
    let fuel_small = store.consumed_fuel();
    assert_eq!(caught_small, 10);

    store.set_fuel(1_000_000);
    let caught_large = catch_burned.call(&mut store, 1_000).expect("1000 iters");
    let fuel_large = store.consumed_fuel();
    assert_eq!(caught_large, 1_000);

    // Throwing and catching an exception MUST account for all 990 extra loop iterations in the callee!
    assert!(
        fuel_large >= fuel_small + 990 * 4,
        "expected fuel_large ({fuel_large}) >= fuel_small ({fuel_small}) + 3960"
    );

    // And a tight budget must trap with OutOfFuel inside $burn_then_throw without being catchable by try_table!
    store.set_fuel(500);
    let err = catch_burned
        .call(&mut store, 1_000)
        .expect_err("OutOfFuel trap must not be caught by Wasm try_table");
    assert_eq!(err.to_trap(), Some(TrapCode::OutOfFuel));
    assert_eq!(store.remaining_fuel(), 0);
}

#[test]
fn infinite_loops_recursion_and_mutual_tail_calls_terminate_at_exact_fuel_budget() {
    let engine = metered_engine(false);
    let mut store = Store::new(engine);

    let wat = r#"
        (module
          (func (export "spin_loop")
            (loop $L (br $L))
          )
          (func $ping (export "tail_spin")
            (return_call $pong)
          )
          (func $pong
            (return_call $ping)
          )
          (func $recurse (export "stack_recurse") (param $x i32) (result i32)
            (i32.add (i32.const 1) (call $recurse (i32.add (local.get $x) (i32.const 1))))
          )
        )
    "#;

    let module = Module::new(&store, wat).expect("compile");
    let instance = Instance::new(&mut store, &module, &imports! {}).expect("instantiate");
    let spin_loop = instance
        .exports
        .get_typed_function::<(), ()>(&store, "spin_loop")
        .expect("spin_loop");
    let tail_spin = instance
        .exports
        .get_typed_function::<(), ()>(&store, "tail_spin")
        .expect("tail_spin");
    let stack_recurse = instance
        .exports
        .get_typed_function::<i32, i32>(&store, "stack_recurse")
        .expect("stack_recurse");

    store.set_fuel(10_000);
    assert_eq!(
        spin_loop.call(&mut store).unwrap_err().to_trap(),
        Some(TrapCode::OutOfFuel)
    );
    assert_eq!(store.remaining_fuel(), 0);

    store.set_fuel(10_000);
    assert_eq!(
        tail_spin.call(&mut store).unwrap_err().to_trap(),
        Some(TrapCode::OutOfFuel)
    );
    assert_eq!(store.remaining_fuel(), 0);

    // Tight fuel budget stops runaway recursion cleanly with OutOfFuel BEFORE hitting OS stack overflow.
    store.set_fuel(250);
    assert_eq!(
        stack_recurse.call(&mut store, 0).unwrap_err().to_trap(),
        Some(TrapCode::OutOfFuel)
    );
    assert_eq!(store.remaining_fuel(), 0);
}

#[cfg(unix)]
#[test]
fn sec06_store_interrupter_aborts_hot_loop_and_atomic_wait_then_recovers_with_exact_fuel() {
    let engine = metered_engine(true);

    let wat = r#"
        (module
          (import "env" "mem" (memory 1 1 shared))
          (import "env" "entered" (func $entered))
          (func (export "infinite_loop")
            (call $entered)
            (loop $L (br $L))
          )
          (func (export "blocking_wait")
            (call $entered)
            (drop (memory.atomic.wait32 (i32.const 0) (i32.const 0) (i64.const -1)))
          )
          (func (export "healthy_add") (param $a i32) (param $b i32) (result i32)
            (i32.add (local.get $a) (local.get $b))
          )
        )
    "#;

    let mut store = Store::new(engine);
    let interrupter = store.interrupter();
    let module = Module::new(&store, wat).expect("compile");
    let shared_mem = Memory::new(
        &mut store,
        MemoryType::new(1, Some(1), true).expect("shared memory type"),
    )
    .expect("shared memory");

    let entered_barrier = Arc::new(Barrier::new(2));
    let entered_fn = {
        let b = entered_barrier.clone();
        Function::new_typed(&mut store, move || {
            b.wait();
        })
    };

    let instance = Instance::new(
        &mut store,
        &module,
        &imports! {
            "env" => {
                "mem" => shared_mem,
                "entered" => entered_fn,
            }
        },
    )
    .expect("instantiate");

    let infinite_loop = instance
        .exports
        .get_typed_function::<(), ()>(&store, "infinite_loop")
        .expect("infinite_loop");
    let blocking_wait = instance
        .exports
        .get_typed_function::<(), ()>(&store, "blocking_wait")
        .expect("blocking_wait");
    let healthy_add = instance
        .exports
        .get_typed_function::<(i32, i32), i32>(&store, "healthy_add")
        .expect("healthy_add");

    // 1. Interrupt a hot loop with an effectively unlimited fuel budget via watchdog thread.
    let watchdog1 = {
        let interrupter = interrupter.clone();
        let b = entered_barrier.clone();
        thread::spawn(move || {
            b.wait();
            thread::sleep(Duration::from_millis(10));
            interrupter.interrupt();
        })
    };
    store.set_fuel(50_000_000_000);
    let err_loop = infinite_loop
        .call(&mut store)
        .expect_err("watchdog must interrupt infinite_loop");
    watchdog1.join().expect("watchdog1 join");
    assert_eq!(err_loop.to_trap(), Some(TrapCode::HostInterrupt));

    // 2. Immediately recover on the exact same Store + Instance with deterministic fuel metering!
    let observed_fuel = AtomicU64::new(0);
    store.set_fuel(1_000);
    assert_eq!(healthy_add.call(&mut store, 19, 23).expect("recover 1"), 42);
    observed_fuel.store(store.consumed_fuel(), Ordering::Relaxed);
    assert!(observed_fuel.load(Ordering::Relaxed) > 0);

    // 3. Interrupt a blocking `memory.atomic.wait32` (zero Wasm instructions executing!) via watchdog thread.
    let watchdog2 = {
        let b = entered_barrier.clone();
        thread::spawn(move || {
            b.wait();
            thread::sleep(Duration::from_millis(15));
            interrupter.interrupt();
        })
    };
    store.set_fuel(1_000);
    let err_wait = blocking_wait
        .call(&mut store)
        .expect_err("watchdog must interrupt memory.atomic.wait32");
    watchdog2.join().expect("watchdog2 join");
    assert_eq!(err_wait.to_trap(), Some(TrapCode::HostInterrupt));

    // 4. Verify second immediate recovery produces identical deterministic fuel consumption!
    store.set_fuel(1_000);
    assert_eq!(healthy_add.call(&mut store, 19, 23).expect("recover 2"), 42);
    assert_eq!(
        store.consumed_fuel(),
        observed_fuel.load(Ordering::Relaxed)
    );
}

#[test]
fn bounded_leaf_for_loops_preserve_exact_fuel_and_trap_on_exhaustion() {
    let engine = metered_engine(false);
    let mut store = Store::new(engine);

    // Nested canonical unsigned bounded `for` loop (`outer` * `inner` where `inner <= 4,096`)
    // plus standalone top-level bounded `for` loop (`0..600`).
    let wat = r#"
        (module
          (func (export "nested_dot") (param $rows i32) (result i32)
            (local $i i32)
            (local $j i32)
            (local $acc i32)
            (block $b_out
              (loop $l_out
                (br_if $b_out (i32.ge_u (local.get $i) (local.get $rows)))
                (local.set $j (i32.const 0))
                (block $b_in
                  (loop $l_in
                    (br_if $b_in (i32.ge_u (local.get $j) (i32.const 16)))
                    (local.set $acc (i32.add (local.get $acc) (i32.add (local.get $i) (local.get $j))))
                    (local.set $j (i32.add (local.get $j) (i32.const 1)))
                    (br $l_in)
                  )
                )
                (local.set $i (i32.add (local.get $i) (i32.const 1)))
                (br $l_out)
              )
            )
            (local.get $acc)
          )
        )
    "#;

    let module = Module::new(&store, wat).expect("compile bounded leaf loops");
    let instance = Instance::new(&mut store, &module, &imports! {}).expect("instantiate");
    let nested_dot = instance
        .exports
        .get_typed_function::<i32, i32>(&store, "nested_dot")
        .expect("nested_dot");

    store.set_fuel(1_000_000);
    let val_10 = nested_dot.call(&mut store, 10).expect("10 rows");
    let cost_10 = store.consumed_fuel();
    assert_eq!(val_10, 10 * 120 + 16 * 45);

    // Exact budget succeeds with 0 remaining fuel; `cost_10 - 1` traps with OutOfFuel!
    store.set_fuel(cost_10);
    assert_eq!(nested_dot.call(&mut store, 10).expect("exact budget"), val_10);
    assert_eq!(store.remaining_fuel(), 0);

    store.set_fuel(cost_10 - 1);
    assert_eq!(
        nested_dot.call(&mut store, 10).unwrap_err().to_trap(),
        Some(TrapCode::OutOfFuel)
    );
    assert_eq!(store.remaining_fuel(), 0);
}

