//! Real engine worlds driven through the lifecycle.
#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;

use wasmer::sys::{BaseTunables, NativeEngineExt};
use wasmer::{Engine, Imports, Instance, MemoryStyle, Module, Pages, Store, WorldExecutor};
use wasmer_world_lifecycle::lifecycle::{
    LifecycleError, Transition, Verb, WorldId, WorldRecord, WorldState,
};
use wasmer_world_lifecycle::{Error, World, WorldHost};

/// Keeps a counter in memory and a sum in a private global, so a test sees
/// whether both kinds of state travel together.
const GUEST: &str = r#"
(module
  (memory (export "memory") 2 16)
  (global $sum (mut i32) (i32.const 0))
  (func (export "add") (param $n i32) (result i32)
    (i32.store (i32.const 70000)
      (i32.add (i32.load (i32.const 70000)) (i32.const 1)))
    (global.set $sum (i32.add (global.get $sum) (local.get $n)))
    (i32.add
      (i32.mul (i32.load (i32.const 70000)) (i32.const 1000))
      (global.get $sum)))
  (func (export "trap") (param $n i32) (result i32)
    (i32.store (i32.const 70000) (i32.const 99))
    (global.set $sum (i32.const 99))
    unreachable))
"#;

struct Fixture {
    engine: Engine,
    module: Module,
    images: tempfile::TempDir,
    host: Arc<WorldHost>,
}

fn fixture() -> Fixture {
    let mut engine = Engine::default();
    engine.set_tunables(
        BaseTunables::new()
            .with_memory_style(MemoryStyle::Dynamic {
                offset_guard_size: 0,
            })
            .with_cow_memory(Pages::try_from_pages(16).unwrap()),
    );
    let module = Module::new(&engine, GUEST).unwrap();
    let images = tempfile::tempdir().unwrap();
    let host = WorldHost::new(engine.clone(), images.path());
    Fixture {
        engine,
        module,
        images,
        host,
    }
}

impl Fixture {
    fn executor(&self) -> WorldExecutor {
        let mut store = Store::new(self.engine.clone());
        let instance = Instance::new(&mut store, &self.module, &Imports::new()).unwrap();
        WorldExecutor::from_single_instance(store, instance).unwrap()
    }

    fn world(&self, executor: &WorldExecutor, id: u8) -> World {
        World::create(&self.host, self::id(id), executor, b"new".to_vec()).unwrap()
    }

    fn images(&self) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(self.images.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

fn id(n: u8) -> WorldId {
    WorldId::from_bytes([n; 16])
}

fn call(executor: &mut WorldExecutor, name: &str, n: i32) -> Result<i32, wasmer::RuntimeError> {
    let (store, instance, _, _, _) = executor.parts_mut();
    let function = instance
        .exports
        .get_typed_function::<i32, i32>(&*store, name)
        .unwrap();
    function.call(store, n)
}

/// One whole run. The guest returns `1000 * calls + sum`.
fn add(world: &mut World, executor: &mut WorldExecutor, n: i32) -> i32 {
    let mut run = world.run(executor).unwrap();
    assert_eq!(run.record().state(), WorldState::Running);
    let result = call(run.executor(), "add", n).unwrap();
    *run.context_mut() = result.to_string().into_bytes();
    run.pause().unwrap();
    result
}

/// What a store would hand back in another process.
fn stored(world: &World) -> WorldRecord {
    WorldRecord::from_json(&world.record().to_json().unwrap()).unwrap()
}

fn illegal<T>(result: Result<T, Error>, verb: Verb, from: WorldState) {
    match result {
        Err(Error::Lifecycle(error)) => {
            assert_eq!(error, LifecycleError::Illegal { verb, from });
        }
        Err(other) => panic!("expected an illegal {verb}, got {other}"),
        Ok(_) => panic!("{verb} was allowed from {from}"),
    }
}

#[test]
fn a_world_lives_from_create_to_delete() {
    let fixture = fixture();
    let mut executor = fixture.executor();

    // Create and run.
    let mut world = fixture.world(&executor, 1);
    assert_eq!(add(&mut world, &mut executor, 5), 1005);
    assert_eq!(add(&mut world, &mut executor, 6), 2011);
    assert_eq!(world.context(), Some(&b"2011"[..]));

    // Checkpoint, then fork. Parent and child go separate ways.
    world.checkpoint().unwrap();
    let mut child = world.fork(id(2)).unwrap();
    assert_eq!(child.record().parent(), Some(id(1)));
    assert_eq!(add(&mut child, &mut executor, 100), 3111);
    assert_eq!(add(&mut world, &mut executor, 1), 3012);
    assert_eq!(add(&mut child, &mut executor, 100), 4211);

    // Hibernate. Only its record and its image are left.
    world.hibernate().unwrap();
    assert_eq!(world.context(), None);
    illegal(world.run(&mut executor), Verb::Run, WorldState::Hibernated);
    illegal(world.fork(id(3)), Verb::Fork, WorldState::Hibernated);
    let record = stored(&world);
    drop(world);

    // Wake from the stored record, on another executor.
    let mut other = fixture.executor();
    let mut world = World::open(&fixture.host, record).unwrap();
    world.wake().unwrap();
    assert_eq!(world.context(), Some(&b"3012"[..]));
    assert_eq!(add(&mut world, &mut other, 1), 4013);

    // The checkpoint still holds the older state.
    world.restore().unwrap();
    assert_eq!(world.context(), Some(&b"2011"[..]));
    assert_eq!(add(&mut world, &mut other, 1), 3012);

    // Delete removes its images. The child lives on.
    assert_eq!(fixture.images().len(), 2);
    world.delete().unwrap();
    assert!(fixture.images().is_empty());
    assert_eq!(stored(&world).state(), WorldState::Deleted);
    illegal(world.run(&mut other), Verb::Run, WorldState::Deleted);
    illegal(world.wake(), Verb::Wake, WorldState::Deleted);
    illegal(world.delete(), Verb::Delete, WorldState::Deleted);
    assert_eq!(add(&mut child, &mut other, 1), 5212);
}

#[test]
fn a_trap_or_an_abandoned_run_leaves_the_world_as_it_was() {
    let fixture = fixture();
    let mut executor = fixture.executor();
    let mut world = fixture.world(&executor, 1);
    add(&mut world, &mut executor, 5);

    let mut run = world.run(&mut executor).unwrap();
    call(run.executor(), "trap", 0).unwrap_err();
    run.context_mut().clear();
    drop(run);
    assert_eq!(world.record().state(), WorldState::Ready);
    assert_eq!(world.context(), Some(&b"1005"[..]));
    assert_eq!(add(&mut world, &mut executor, 5), 2010);
}

#[test]
fn a_fork_of_a_woken_world_outlives_its_parents_image() {
    let fixture = fixture();
    let mut executor = fixture.executor();
    let mut world = fixture.world(&executor, 1);
    add(&mut world, &mut executor, 5);
    world.hibernate().unwrap();
    world.wake().unwrap();
    let mut child = world.fork(id(2)).unwrap();
    // The child has not touched its memory yet, so it still needs the image.
    world.hibernate().unwrap();
    world.delete().unwrap();
    assert!(fixture.images().is_empty());
    assert_eq!(add(&mut child, &mut executor, 5), 2010);
}

#[test]
fn a_failed_operation_keeps_the_state() {
    let fixture = fixture();
    let mut executor = fixture.executor();
    let mut world = fixture.world(&executor, 1);
    add(&mut world, &mut executor, 5);

    // Hibernate and checkpoint with nowhere to write.
    let nowhere = WorldHost::new(fixture.engine.clone(), fixture.images.path().join("none"));
    let mut stuck = World::create(&nowhere, id(9), &executor, Vec::new()).unwrap();
    let before = stuck.record().clone();
    assert!(matches!(stuck.hibernate(), Err(Error::Hibernation(_))));
    assert!(matches!(stuck.checkpoint(), Err(Error::Io(_))));
    assert_eq!(*stuck.record(), before);
    add(&mut stuck, &mut executor, 1);

    // Restore when the file holds a state other than the recorded one.
    world.checkpoint().unwrap();
    let mut other = World::create(&fixture.host, id(2), &executor, b"other".to_vec()).unwrap();
    other.checkpoint().unwrap();
    let path = |world: &World| world.record().checkpoint().unwrap().location.clone();
    std::fs::copy(path(&other), path(&world)).unwrap();
    assert!(matches!(world.restore(), Err(Error::Engine(_))));
    assert_eq!(add(&mut world, &mut executor, 5), 2010);

    // Wake a damaged image, then give up on it and go back to a checkpoint.
    world.checkpoint().unwrap();
    world.hibernate().unwrap();
    std::fs::write(&world.record().image().unwrap().location, b"damaged").unwrap();
    assert!(matches!(world.wake(), Err(Error::Hibernation(_))));
    assert_eq!(world.record().state(), WorldState::Hibernated);
    world.fail("image damaged").unwrap();
    assert_eq!(world.record().reason(), Some("image damaged"));
    illegal(world.run(&mut executor), Verb::Run, WorldState::Failed);
    world.restore().unwrap();
    assert_eq!(add(&mut world, &mut executor, 5), 3015);
}

#[test]
fn a_world_whose_host_died_is_recovered_from_its_checkpoint() {
    let fixture = fixture();
    let mut executor = fixture.executor();
    let mut world = fixture.world(&executor, 1);
    add(&mut world, &mut executor, 5);
    world.checkpoint().unwrap();
    let run = world.run(&mut executor).unwrap();
    let mut record = WorldRecord::from_json(&run.record().to_json().unwrap()).unwrap();
    drop(run);
    drop(world);

    // A record that claims live state is not silently taken over.
    let taken = World::open(&fixture.host, record.clone());
    assert!(matches!(taken, Err(Error::NotHeld(world)) if world == id(1)));
    record.apply(Transition::Fail("host died".into())).unwrap();
    let mut world = World::open(&fixture.host, record).unwrap();
    world.restore().unwrap();
    assert_eq!(add(&mut world, &mut executor, 5), 2010);
}

#[test]
fn migration_is_refused_as_unimplemented() {
    let fixture = fixture();
    let executor = fixture.executor();
    let mut world = fixture.world(&executor, 1);
    world.hibernate().unwrap();
    assert!(Path::new(&world.record().image().unwrap().location).exists());
    assert_eq!(
        world.record().check(Verb::Migrate),
        Err(LifecycleError::Unimplemented(Verb::Migrate))
    );
}
