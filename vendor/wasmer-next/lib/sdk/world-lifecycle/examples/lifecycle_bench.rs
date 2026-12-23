//! CTL-01: what the lifecycle adds to plain engine calls. Prints one JSON object.
//!
//! `record_*` samples time a batch of record operations with no engine, because
//! one is shorter than the clock's resolution. Every other pair times the same
//! work done by calling the engine directly and through [`World`], alternating
//! so that background load falls on both.
#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    bench::run()
}

#[cfg(unix)]
mod bench {
    use serde_json::{Map, Value, json};
    use std::{hint::black_box, io::Write, path::Path, time::Instant};
    use wasmer::sys::{BaseTunables, NativeEngineExt};
    use wasmer::{
        CheckpointCompression, Engine, HibernateOptions, Imports, Instance, MemoryStyle, Module,
        Pages, Store, WakeOptions, WorldExecutor, WorldSlot,
    };
    use wasmer_latency::nanoseconds;
    use wasmer_world_lifecycle::lifecycle::{ImageRef, Transition, WorldId, WorldRecord};
    use wasmer_world_lifecycle::{World, WorldHost};

    type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

    const BATCH: usize = 1_000;
    const WARM_UP: usize = 100;
    /// Committed guest memory: 4 MiB, of which `fill` dirties 1 MiB.
    const GUEST: &str = r#"
    (module
      (memory (export "memory") 64 64)
      (func (export "fill") (param $n i32) (result i32)
        (local $at i32)
        (loop $next
          (i32.store (local.get $at) (i32.add (local.get $at) (local.get $n)))
          (local.set $at (i32.add (local.get $at) (i32.const 64)))
          (br_if $next (i32.lt_u (local.get $at) (i32.const 1048576))))
        (local.get $at))
      (func (export "step") (param $n i32) (result i32)
        (i32.store (i32.const 0) (i32.add (i32.load (i32.const 0)) (local.get $n)))
        (i32.load (i32.const 0))))
    "#;

    fn elapsed(work: impl FnOnce() -> Result<()>) -> Result<u64> {
        let start = Instant::now();
        work()?;
        Ok(u64::try_from(start.elapsed().as_nanos())?)
    }

    fn batches(samples: usize, mut work: impl FnMut() -> Result<()>) -> Result<Value> {
        let mut times = Vec::with_capacity(samples);
        for i in 0..samples + WARM_UP {
            let time = elapsed(|| (0..BATCH).try_for_each(|_| work()))?;
            if i >= WARM_UP {
                times.push(time);
            }
        }
        Ok(nanoseconds(&times)?)
    }

    /// Times both sides of each round, swapping which goes first.
    fn pair(
        samples: usize,
        mut direct: impl FnMut() -> Result<()>,
        mut lifecycle: impl FnMut() -> Result<()>,
    ) -> Result<Value> {
        let (mut plain, mut through) = (Vec::new(), Vec::new());
        let warm_up = WARM_UP.min(samples / 10);
        for i in 0..samples + warm_up {
            let (a, b);
            if i % 2 == 0 {
                a = elapsed(&mut direct)?;
                b = elapsed(&mut lifecycle)?;
            } else {
                b = elapsed(&mut lifecycle)?;
                a = elapsed(&mut direct)?;
            }
            if i >= warm_up {
                plain.push(a);
                through.push(b);
            }
        }
        Ok(json!({"direct": nanoseconds(&plain)?, "lifecycle": nanoseconds(&through)?}))
    }

    fn call(executor: &mut WorldExecutor, name: &str) -> Result<i32> {
        let (store, instance, _, _, _) = executor.parts_mut();
        let function = instance
            .exports
            .get_typed_function::<i32, i32>(&*store, name)?;
        Ok(function.call(store, 1)?)
    }

    fn write_durably(path: &Path, bytes: &[u8]) -> Result<()> {
        let directory = path.parent().ok_or("no directory")?;
        let mut file = tempfile::NamedTempFile::new_in(directory)?;
        file.write_all(bytes)?;
        file.as_file().sync_all()?;
        file.persist(path)?;
        std::fs::File::open(directory)?.sync_all()?;
        Ok(())
    }

    fn image() -> ImageRef {
        ImageRef {
            location: "/var/lib/worlds/01010101010101010101010101010101.whib".into(),
            digest: [7; 32],
        }
    }

    pub fn run() -> Result<()> {
        let samples: usize = match std::env::args().nth(1) {
            Some(n) => n.parse()?,
            None => 10_000,
        };
        // Each of these flushes to the drive, which takes milliseconds.
        let durable = (samples / 50).max(1);
        let mut out = Map::new();

        let mut record = WorldRecord::new(WorldId::from_bytes([1; 16]));
        out.insert(
            "record_run_and_pause".into(),
            batches(samples, || {
                black_box(&mut record).apply(Transition::Run)?;
                Ok(black_box(&mut record).apply(Transition::Pause)?)
            })?,
        );
        let mut full = record.fork(WorldId::from_bytes([2; 16]))?;
        full.apply(Transition::Checkpoint(image()))?;
        full.apply(Transition::Hibernate(image()))?;
        let bytes = full.to_json()?;
        out.insert("record_json_bytes".into(), bytes.len().into());
        out.insert(
            "record_encode".into(),
            batches(samples / 10, || {
                black_box(black_box(&full).to_json()?);
                Ok(())
            })?,
        );
        out.insert(
            "record_decode".into(),
            batches(samples / 10, || {
                black_box(WorldRecord::from_json(black_box(&bytes))?);
                Ok(())
            })?,
        );

        let mut engine = Engine::default();
        engine.set_tunables(
            BaseTunables::new()
                .with_memory_style(MemoryStyle::Dynamic {
                    offset_guard_size: 0,
                })
                .with_cow_memory(Pages::try_from_pages(64)?),
        );
        let module = Module::new(&engine, GUEST)?;
        let executor = || -> Result<WorldExecutor> {
            let mut store = Store::new(engine.clone());
            let instance = Instance::new(&mut store, &module, &Imports::new())?;
            Ok(WorldExecutor::from_single_instance(store, instance)?)
        };
        let images = tempfile::tempdir()?;
        let host = WorldHost::new(engine.clone(), images.path());
        let context = b"context".to_vec();

        // One executor and one world for each side, filled the same way.
        let (mut plain_executor, mut executor) = (executor()?, executor()?);
        call(&mut plain_executor, "fill")?;
        call(&mut executor, "fill")?;
        let mut slot = plain_executor.checkpoint_slot(context.clone())?;
        let mut world = World::create(&host, WorldId::from_bytes([3; 16]), &executor, context)?;

        out.insert(
            "run_step_pause".into(),
            pair(
                samples,
                || {
                    plain_executor.mount_slot(&slot)?;
                    call(&mut plain_executor, "step")?;
                    slot = plain_executor.checkpoint_slot(slot.context().clone())?;
                    Ok(())
                },
                || {
                    let mut run = world.run(&mut executor)?;
                    call(run.executor(), "step")?;
                    Ok(run.pause()?)
                },
            )?,
        );
        // Same number of steps on both sides, so the states must agree.
        plain_executor.mount_slot(&slot)?;
        let expected = call(&mut plain_executor, "step")?;
        let mut run = world.run(&mut executor)?;
        if call(run.executor(), "step")? != expected {
            return Err("the two sides did different work".into());
        }
        drop(run);

        out.insert(
            "fork".into(),
            pair(
                samples,
                || {
                    black_box(slot.share_snapshot_with(slot.context().clone()));
                    Ok(())
                },
                || {
                    black_box(world.fork(WorldId::from_bytes([4; 16]))?);
                    Ok(())
                },
            )?,
        );
        let path = images.path().join("direct.wchk");
        out.insert(
            "checkpoint_durable".into(),
            pair(
                durable,
                || {
                    let archive =
                        slot.save_checkpoint(&engine, CheckpointCompression::Lz4Fast, |c| {
                            Ok(c.clone())
                        })?;
                    write_durably(&path, archive.as_bytes())
                },
                || Ok(world.checkpoint()?),
            )?,
        );
        let path = images.path().join("direct.whib");
        out.insert(
            "hibernate_durable_and_wake".into(),
            pair(
                durable,
                || {
                    let receipt =
                        slot.hibernate_to_file(&engine, &path, HibernateOptions::default(), |c| {
                            Ok(c.clone())
                        })?;
                    let options = WakeOptions {
                        expected_world_state_digest: Some(receipt.world_state_digest),
                        ..WakeOptions::default()
                    };
                    slot = WorldSlot::wake_from_file(&engine, &path, &options, |c| Ok(c.to_vec()))?;
                    Ok(())
                },
                || {
                    world.hibernate()?;
                    Ok(world.wake()?)
                },
            )?,
        );
        out.insert("batch".into(), BATCH.into());
        println!("{}", Value::Object(out));
        Ok(())
    }
}
