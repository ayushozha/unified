//! A module asyncified by `wasm-opt` suspends inside a host import and is
//! rewound to where it left off.

use wasmer::{
    Function, FunctionEnv, FunctionEnvMut, Instance, Module, Store, TypedFunction, Value, imports,
};
use wasmer_asyncify::{
    Asyncify, AsyncifyCallWrapper, AsyncifyData, AsyncifyEnv, AsyncifyError, AsyncifyFunction,
    AsyncifyState, OnCalledAction, OnCalledHandler, on_called,
};

/// `fixtures/sleep.wat`: `run(x)` returns `x * 10 + sleep(x)`.
const SLEEP_WASM: &[u8] = include_bytes!("fixtures/sleep.asyncify.wasm");

/// Header at 1 KiB, buffer up to the end of the first page.
const DATA: AsyncifyData = AsyncifyData {
    header: 1024,
    end: 65536,
};

#[derive(Default)]
struct Sleeper {
    asyncify: Option<Asyncify>,
    on_called: Option<OnCalledHandler>,
    entries: u32,
    saved_stack_sizes: Vec<u64>,
}

impl AsyncifyEnv for Sleeper {
    fn take_on_called(&mut self) -> Option<OnCalledHandler> {
        self.on_called.take()
    }
}

/// Suspends the guest, then returns `ms * 2` once it has been rewound.
fn sleep(mut ctx: FunctionEnvMut<Sleeper>, ms: i32) -> i32 {
    ctx.data_mut().entries += 1;
    let asyncify = ctx.data().asyncify.clone().unwrap();
    if asyncify.state(&mut ctx).unwrap() == AsyncifyState::Rewinding {
        asyncify.stop_rewind(&mut ctx).unwrap();
        return ms * 2;
    }

    asyncify.start_unwind(&mut ctx, DATA).unwrap();
    let env = ctx.as_ref();
    ctx.data_mut().on_called = Some(on_called(move |mut store| {
        let saved = asyncify.stop_unwind(&mut store, DATA)?;
        // The guest is suspended here; an embedder would await its work.
        let saved_len = saved.end - saved.start;
        env.as_mut(&mut store).saved_stack_sizes.push(saved_len);
        asyncify.start_rewind(&mut store, DATA, saved_len)?;
        Ok(OnCalledAction::InvokeAgain)
    }));
    // Ignored: the guest is unwinding.
    0
}

fn instantiate(store: &mut Store) -> anyhow::Result<(Instance, FunctionEnv<Sleeper>)> {
    let module = Module::new(store, SLEEP_WASM)?;
    let env = FunctionEnv::new(store, Sleeper::default());
    let imports = imports! {
        "env" => { "sleep" => Function::new_typed_with_env(store, &env, sleep) },
    };
    let instance = Instance::new(store, &module, &imports)?;
    env.as_mut(store).asyncify = Some(Asyncify::from_instance(&*store, &instance)?);
    Ok((instance, env))
}

#[test]
fn guest_suspends_and_resumes_where_it_left_off() -> anyhow::Result<()> {
    let mut store = Store::default();
    let (instance, env) = instantiate(&mut store)?;

    let run = instance.exports.get_function("run")?;
    let results = run.call_asyncify(&mut store, &env, &[4.into()])?;
    assert_eq!(results.to_vec(), vec![48.into()]);

    let run: TypedFunction<i32, i32> = run.typed(&store)?;
    let mut asyncify = AsyncifyCallWrapper::new(env.clone());
    assert_eq!(run.call_wrapped(&mut store, &mut asyncify, 5)?, 60);

    let sleeper = env.as_ref(&store);
    assert_eq!(sleeper.entries, 4);
    assert_eq!(sleeper.saved_stack_sizes.len(), 2);
    assert!(sleeper.saved_stack_sizes.iter().all(|size| *size > 0));
    let asyncify = sleeper.asyncify.clone().unwrap();
    assert_eq!(asyncify.state(&mut store)?, AsyncifyState::Normal);
    Ok(())
}

/// A host that makes its own calls suspends and resumes the same guest
/// through [`Asyncify::call_with`].
#[test]
fn a_host_that_calls_by_itself_suspends_and_resumes_the_guest() -> anyhow::Result<()> {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    use wasmer::RuntimeError;
    use wasmer_asyncify::{AsyncifyHost, Unwound};

    #[derive(Default)]
    struct Napper {
        asyncify: Option<Asyncify>,
        unwinding: bool,
    }

    /// Suspends the guest, then returns `ms * 2` once it has been rewound.
    fn nap(mut ctx: FunctionEnvMut<Napper>, ms: i32) -> i32 {
        let asyncify = ctx.data().asyncify.clone().unwrap();
        if asyncify.state(&mut ctx).unwrap() == AsyncifyState::Rewinding {
            asyncify.stop_rewind(&mut ctx).unwrap();
            return ms * 2;
        }
        asyncify.start_unwind(&mut ctx, DATA).unwrap();
        ctx.data_mut().unwinding = true;
        0
    }

    struct Host {
        store: Store,
        env: FunctionEnv<Napper>,
        unwinds: u32,
    }

    impl AsyncifyHost for Host {
        type Unwind = ();

        async fn invoke(
            &mut self,
            function: &Function,
            args: &[Value],
        ) -> Result<Box<[Value]>, RuntimeError> {
            function.call(&mut self.store, args)
        }

        async fn take_unwind(&mut self) -> Result<Option<()>, RuntimeError> {
            let napper = self.env.as_mut(&mut self.store);
            Ok(std::mem::take(&mut napper.unwinding).then_some(()))
        }

        async fn unwound(&mut self, (): ()) -> Result<Unwound, RuntimeError> {
            self.unwinds += 1;
            // The header still says where the saved stack ends.
            Ok(Unwound::Rewind {
                header: DATA.header,
            })
        }
    }

    let mut store = Store::default();
    let module = Module::new(&store, SLEEP_WASM)?;
    let env = FunctionEnv::new(&mut store, Napper::default());
    let imports = imports! {
        "env" => { "sleep" => Function::new_typed_with_env(&mut store, &env, nap) },
    };
    let instance = Instance::new(&mut store, &module, &imports)?;
    let asyncify = Asyncify::from_instance(&store, &instance)?;
    env.as_mut(&mut store).asyncify = Some(asyncify.clone());
    let run = instance.exports.get_function("run")?.clone();

    let mut host = Host {
        store,
        env,
        unwinds: 0,
    };
    let results = {
        let mut call = pin!(asyncify.call_with(&mut host, &run, &[Value::I32(4)]));
        match call.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(results) => results,
            Poll::Pending => panic!("the host does not wait"),
        }
    };
    assert_eq!(results?.to_vec(), vec![Value::I32(48)]);
    assert_eq!(host.unwinds, 1);
    assert_eq!(asyncify.state(&mut host.store)?, AsyncifyState::Normal);
    Ok(())
}

/// The exports a caller can call by itself are the module's.
#[test]
fn exports_can_be_called_by_hand() -> anyhow::Result<()> {
    let mut store = Store::default();
    let (instance, env) = instantiate(&mut store)?;
    let asyncify = env.as_ref(&store).asyncify.clone().unwrap();

    for (function, name) in [
        (asyncify.start_unwind_function(), "asyncify_start_unwind"),
        (asyncify.stop_unwind_function(), "asyncify_stop_unwind"),
        (asyncify.start_rewind_function(), "asyncify_start_rewind"),
        (asyncify.stop_rewind_function(), "asyncify_stop_rewind"),
    ] {
        assert_eq!(&function, instance.exports.get_function(name)?, "{name}");
    }
    assert_eq!(asyncify.header_ptr(DATA.header)?, Value::I32(1024));
    assert!(asyncify.header_ptr(u64::from(u32::MAX) + 1).is_err());
    Ok(())
}

/// `asyncify_get_state` is not needed to resolve the exports.
#[test]
fn a_module_without_get_state_has_no_state() -> anyhow::Result<()> {
    let mut store = Store::default();
    let module = Module::new(
        &store,
        r#"(module
            (memory (export "memory") 1)
            (func (export "asyncify_start_unwind") (param i32))
            (func (export "asyncify_stop_unwind"))
            (func (export "asyncify_start_rewind") (param i32))
            (func (export "asyncify_stop_rewind")))"#,
    )?;
    let instance = Instance::new(&mut store, &module, &imports! {})?;
    let asyncify = Asyncify::from_instance(&store, &instance)?;
    assert_eq!(asyncify.header_size(), 8);
    assert!(matches!(
        asyncify.state(&mut store),
        Err(AsyncifyError::NoState)
    ));
    Ok(())
}

/// An `asyncify_get_state` that does not return an `i32` is no reason to
/// reject the module: only [`Asyncify::state`] would call it.
#[test]
fn a_get_state_of_another_type_counts_as_missing() -> anyhow::Result<()> {
    let mut store = Store::default();
    let module = Module::new(
        &store,
        r#"(module
            (memory (export "memory") 1)
            (func (export "asyncify_start_unwind") (param i32))
            (func (export "asyncify_stop_unwind"))
            (func (export "asyncify_start_rewind") (param i32))
            (func (export "asyncify_stop_rewind"))
            (func (export "asyncify_get_state") (result i64) i64.const 0))"#,
    )?;
    let instance = Instance::new(&mut store, &module, &imports! {})?;
    let asyncify = Asyncify::from_instance(&store, &instance)?;
    assert!(matches!(
        asyncify.state(&mut store),
        Err(AsyncifyError::NoState)
    ));
    Ok(())
}

/// The guest owns the header, so `stop_unwind` does not trust the `current`
/// it reads back: the saved stack lies inside the buffer or the call fails.
#[test]
fn stop_unwind_rejects_a_header_that_leaves_the_buffer() -> anyhow::Result<()> {
    let mut store = Store::default();
    let module = Module::new(
        &store,
        r#"(module
            (memory (export "memory") 1)
            (global $stops (mut i32) (i32.const 0))
            (func (export "asyncify_start_unwind") (param i32))
            (func (export "asyncify_stop_unwind")
                (global.set $stops (i32.add (global.get $stops) (i32.const 1))))
            (func (export "asyncify_start_rewind") (param i32))
            (func (export "asyncify_stop_rewind"))
            (func (export "stops") (result i32) global.get $stops))"#,
    )?;
    let instance = Instance::new(&mut store, &module, &imports! {})?;
    let asyncify = Asyncify::from_instance(&store, &instance)?;
    let memory = instance.exports.get_memory("memory")?.clone();
    let stops: TypedFunction<(), i32> = instance.exports.get_typed_function(&store, "stops")?;
    let data = AsyncifyData {
        header: 1024,
        end: 2048,
    };

    // What the guest leaves in `current`, and the saved stack it stands for.
    for (current, saved) in [
        (1032_u32, Some(1032..1032)),
        (1500, Some(1032..1500)),
        (2048, Some(1032..2048)),
        (0, None),
        (1031, None),
        (2049, None),
    ] {
        asyncify.start_unwind(&mut store, data)?;
        memory.view(&store).write(1024, &current.to_le_bytes())?;
        match (asyncify.stop_unwind(&mut store, data), saved) {
            (Ok(range), Some(saved)) => assert_eq!(range, saved, "current {current}"),
            (Err(AsyncifyError::InvalidData), None) => {}
            (result, _) => panic!("current {current}: {result:?}"),
        }
    }
    // The unwind is stopped either way.
    assert_eq!(stops.call(&mut store)?, 6);
    Ok(())
}

#[test]
fn modules_without_asyncify_are_rejected() -> anyhow::Result<()> {
    let mut store = Store::default();
    let module = Module::new(&store, r#"(module (memory (export "memory") 1))"#)?;
    let instance = Instance::new(&mut store, &module, &imports! {})?;
    assert!(Asyncify::from_instance(&store, &instance).is_err());
    Ok(())
}
