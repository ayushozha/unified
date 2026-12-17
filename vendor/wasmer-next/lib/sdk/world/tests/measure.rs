//! Reproducible comparisons for the public SDK. No engine internals.
#![cfg(target_os = "macos")]

use sha2::{Digest, Sha256};
use std::time::Instant;
use wasmer_world::{Error, Limits, Program, Value};

fn memory() -> [u64; 2] {
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: Darwin writes into our aligned, exclusive v2 struct. Read only on success.
    let data = unsafe {
        let rc = libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V2,
            usage.as_mut_ptr().cast(),
        );
        assert_eq!(rc, 0, "{}", std::io::Error::last_os_error());
        usage.assume_init()
    };
    [data.ri_phys_footprint, data.ri_resident_size]
}

const SOURCE: &[u8] = include_bytes!("fixtures/counter.wat");

#[test]
#[ignore = "run with benchmarks/wlk/world.py"]
fn measure_create() -> Result<(), Error> {
    let reuse = std::env::var_os("WORLD_REUSE").is_some();
    let mut times = Vec::with_capacity(257);
    let mut digest = Sha256::new();
    let start = memory();
    let compile = || Program::compile(SOURCE, Limits::default());
    let setup = Instant::now();
    let program = reuse.then(compile).transpose()?;
    let setup_ns = setup.elapsed().as_nanos();
    let timer = Instant::now();
    for n in 0..257 {
        let op = Instant::now();
        let mut w = match &program {
            Some(p) => p.create(),
            None => compile()?.create(),
        };
        let result = w.call("step", &[Value::I32(n)])?;
        times.push(op.elapsed().as_nanos());
        let [Value::I32(value)] = &*result else {
            return Err(Error::Signature);
        };
        assert_eq!(*value, n + 1);
        digest.update(value.to_le_bytes());
    }
    let elapsed_ns = timer.elapsed().as_nanos();
    let live = memory();
    let sha256: [u8; 32] = digest.finalize().into();
    let cold = times[0];
    let warm = &times[1..];
    println!(
        r#"WLK_RESULT {{"reuse":{reuse},"setup_ns":{setup_ns},"cold":{cold},"warm":{warm:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{sha256:?}}}"#
    );
    Ok(())
}

#[test]
#[ignore = "run with benchmarks/wlk/pool_admission.py"]
fn measure_admission() -> Result<(), Error> {
    measure_batches(std::env::var_os("WORLD_ADMISSION").is_some(), false, 1025)
}

#[test]
#[ignore = "run with benchmarks/wlk/worker_placement.py"]
fn measure_placement() -> Result<(), Error> {
    measure_batches(
        true,
        std::env::var_os("WORLD_USER_INITIATED").is_some(),
        5001,
    )
}

fn measure_batches(guarded: bool, placed: bool, steps: usize) -> Result<(), Error> {
    use wasmer_world::{Pool, PoolAdmission, WorkerPlacement, World};

    const LANES: usize = 64;
    const WORKERS: usize = 4;
    let start = memory();
    let setup = Instant::now();
    let template = World::create(include_bytes!("fixtures/episode.wat"))?;
    let policy = PoolAdmission::new(LANES, Some(u64::MAX))?;
    let mut pool = if placed {
        Pool::with_placement(
            &template,
            LANES,
            &[WorkerPlacement::UserInitiated; WORKERS],
            Some(policy.clone()),
        )?
    } else if guarded {
        Pool::with_admission(&template, LANES, Some(WORKERS), policy.clone())?
    } else {
        Pool::new(&template, LANES, Some(WORKERS))?
    };
    let setup_ns = setup.elapsed().as_nanos();
    let actions: Vec<i32> = (0..LANES).map(|i| (i % 7) as i32 + 4).collect();
    let mut digest = Sha256::new();
    let mut times = Vec::with_capacity(steps);
    let mut warm_start = Instant::now();
    for turn in 1..=steps {
        let timer = Instant::now();
        if turn == 2 {
            warm_start = timer;
        }
        let result = pool.step_batch(&actions)?;
        times.push(timer.elapsed().as_nanos());
        assert_eq!(policy.outstanding(), 0);
        assert_eq!(result.len(), LANES);
        for (step, &action) in result.iter().zip(&actions) {
            assert_eq!(step.observation, action * turn as i32);
            assert_eq!(step.number, turn as u64);
            assert_eq!(step.reward, f64::from(action));
            assert!(!step.terminated && !step.truncated);
            digest.update(step.observation.to_le_bytes());
        }
    }
    let elapsed_ns = warm_start.elapsed().as_nanos();
    let live = memory();
    let sha256: [u8; 32] = digest.finalize().into();
    let cold = times[0];
    let warm = &times[1..];
    println!(
        r#"WLK_RESULT {{"guarded":{guarded},"placed":{placed},"lanes":{LANES},"setup_ns":{setup_ns},"cold":{cold},"warm":{warm:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{sha256:?}}}"#
    );
    Ok(())
}

#[test]
#[ignore = "run with benchmarks/wlk/call_deadline.py"]
fn measure_deadlines() -> Result<(), Error> {
    use std::time::Duration;
    use wasmer_world::World;

    const COUNT: usize = 10_001;
    let dynamic = std::env::var_os("WORLD_DYNAMIC_DEADLINE").is_some();
    let start = memory();
    let setup = Instant::now();
    let mut world = World::builder(SOURCE)
        .timeout(Duration::from_secs(2))
        .create()?;
    let mut digest = Sha256::new();
    let mut times = Vec::with_capacity(COUNT);
    let setup_ns = setup.elapsed().as_nanos();
    let mut warm_start = Instant::now();
    for turn in 1..=COUNT {
        let begin = Instant::now();
        if turn == 2 {
            warm_start = begin;
        }
        let args = [Value::I32(2)];
        let result = if dynamic {
            let remaining = if turn % 2 == 0 { 250 } else { 1_000 };
            world.call_until("step", &args, begin + Duration::from_millis(remaining))?
        } else {
            world.call("step", &args)?
        };
        times.push(begin.elapsed().as_nanos());
        let [Value::I32(value)] = &*result else {
            return Err(Error::Signature);
        };
        assert_eq!(*value, turn as i32 * 3);
        digest.update(value.to_le_bytes());
    }
    let elapsed_ns = warm_start.elapsed().as_nanos();
    let live = memory();
    let sha256: [u8; 32] = digest.finalize().into();
    let cold = times[0];
    let warm = &times[1..];
    println!(
        r#"WLK_RESULT {{"dynamic":{dynamic},"setup_ns":{setup_ns},"cold":{cold},"warm":{warm:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{sha256:?}}}"#
    );
    Ok(())
}

#[test]
#[ignore = "run with benchmarks/wlk/reactor_sessions.py"]
fn measure_reactor_sessions() -> Result<(), Error> {
    use std::time::Duration;
    use wasmer_world::{Reactor, WorldConfig};
    // Same stateful step. The reactor also pays to copy each request and reply.
    const MODULE: &str = r#"(module
        (memory (export "memory") 3 3)
        (func (export "_initialize"))
        (func (export "boot") (result i32) i32.const 1)
        (func (export "text_ptr") (result i32) i32.const 0)
        (func (export "output_ptr") (result i32) i32.const 65536)
        (func (export "value_ptr") (result i32) i32.const 131072)
        (global $total (mut i32) (i32.const 0))
        (func $step (export "step") (param i32) (result i32)
            (global.set $total (i32.add (global.get $total) (local.get 0)))
            (i32.store (i32.const 131072) (global.get $total))
            (global.get $total))
        (func (export "run") (param i32 i32) (result i64)
            (drop (call $step (local.get 0))) (i64.const 4)))"#;
    let lazy = std::env::var_os("REACTOR_LAZY").is_some();
    let mut times = Vec::with_capacity(513);
    let mut digest = Sha256::new();
    let start = memory();
    let limits = Limits {
        pages: 3,
        fuel: 10000,
    };
    let limit = Duration::from_secs(1);
    let setup = Instant::now();
    let reactor = lazy
        .then(|| Reactor::compile(MODULE.as_bytes(), limits))
        .transpose()?;
    let program = (!lazy)
        .then(|| {
            Program::with_config(
                MODULE,
                WorldConfig {
                    limits,
                    timeout: Some(limit),
                },
            )
        })
        .transpose()?;
    let setup_ns = setup.elapsed().as_nanos();
    let warm_start = Instant::now();
    for n in 0..513 {
        let mut actual = [0i32; 10];
        let begin = Instant::now();
        if let Some(program) = &program {
            let mut world = program.create();
            for (i, dest) in actual.iter_mut().enumerate() {
                let size = ((n + i) % 32 + 1) as i32;
                let r = world.call("step", &[Value::I32(size)])?;
                let [Value::I32(v)] = &*r else {
                    return Err(Error::Signature);
                };
                *dest = *v;
            }
        } else if let Some(reactor) = &reactor {
            let mut session = reactor.checkout();
            for (i, dest) in actual.iter_mut().enumerate() {
                let size = (n + i) % 32 + 1;
                let reply = session.call(&[0; 32][..size], 0, Instant::now() + limit)?;
                *dest = i32::from_le_bytes(reply.value.try_into().map_err(|_| Error::Signature)?);
            }
        }
        times.push(begin.elapsed().as_nanos());
        for v in actual {
            digest.update(v.to_le_bytes());
        }
    }
    let elapsed_ns = warm_start.elapsed().as_nanos();
    let live = memory();
    let sha256: [u8; 32] = digest.finalize().into();
    let cold = times[0];
    let warm = &times[1..];
    println!(
        r#"WLK_RESULT {{"lazy":{lazy},"setup_ns":{setup_ns},"cold":{cold},"warm":{warm:?},"elapsed_ns":{elapsed_ns},"start":{start:?},"live":{live:?},"sha256":{sha256:?}}}"#
    );
    Ok(())
}
