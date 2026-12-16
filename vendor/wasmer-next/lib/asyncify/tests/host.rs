//! The loop of [`Asyncify::call_with`], against a module whose asyncify
//! exports only record that they were called.

use std::{
    future::Future,
    pin::pin,
    task::{Context, Poll, Waker},
};

use wasmer::{
    Function, FunctionEnv, FunctionEnvMut, Global, Instance, Module, RuntimeError, Store, Value,
    imports,
};
use wasmer_asyncify::{Asyncify, AsyncifyHost, HeaderFunction, Unwound};

/// `run` returns what `enter` returns. The asyncify exports keep asyncify's
/// state in `state`, and `start_rewind` its argument in `rewound`.
const WAT: &str = r#"(module
    (func $enter (import "env" "enter") (result i32))
    (memory (export "memory") 1)
    (global $state (export "state") (mut i32) (i32.const 0))
    (global $rewound (export "rewound") (mut i32) (i32.const 0))
    (func (export "asyncify_start_unwind") (param i32) (global.set $state (i32.const 1)))
    (func (export "asyncify_stop_unwind") (global.set $state (i32.const 0)))
    (func (export "asyncify_start_rewind") (param i32)
        (global.set $state (i32.const 2))
        (global.set $rewound (local.get 0)))
    (func (export "asyncify_stop_rewind") (global.set $state (i32.const 0)))
    (func (export "run") (result i32) call $enter))"#;

/// What `enter` does on its next entries, first one last.
#[derive(Default)]
struct Script {
    entries: u32,
    next: Vec<Enter>,
    unwinding: Option<u32>,
}

enum Enter {
    /// Leaves this for the loop, as a host function that starts an unwind.
    Unwind(u32),
    Fail(&'static str),
}

fn enter(mut env: FunctionEnvMut<Script>) -> Result<u32, RuntimeError> {
    let script = env.data_mut();
    script.entries += 1;
    match script.next.pop() {
        Some(Enter::Unwind(unwind)) => script.unwinding = Some(unwind),
        Some(Enter::Fail(message)) => return Err(RuntimeError::new(message)),
        None => {}
    }
    Ok(script.entries)
}

/// Calls synchronously, and records what the loop asked for.
struct Host {
    store: Store,
    env: FunctionEnv<Script>,
    run: Function,
    stop_unwind: Function,
    start_rewind: Function,
    state: Global,
    rewound: Global,
    unwound: fn(u32) -> Result<Unwound, RuntimeError>,
    recover: Option<u64>,
    log: Vec<String>,
}

impl AsyncifyHost for Host {
    type Unwind = u32;

    async fn invoke(
        &mut self,
        function: &Function,
        args: &[Value],
    ) -> Result<Box<[Value]>, RuntimeError> {
        let name = if function == &self.run {
            "run"
        } else if function == &self.stop_unwind {
            "stop_unwind"
        } else if function == &self.start_rewind {
            "start_rewind"
        } else {
            "?"
        };
        self.log.push(format!("{name}{args:?}"));
        function.call(&mut self.store, args)
    }

    async fn take_unwind(&mut self) -> Result<Option<u32>, RuntimeError> {
        Ok(self.env.as_mut(&mut self.store).unwinding.take())
    }

    async fn unwound(&mut self, unwind: u32) -> Result<Unwound, RuntimeError> {
        // `asyncify_stop_unwind` ran before this.
        assert_eq!(self.state.get(&mut self.store), Value::I32(0));
        self.log.push(format!("unwound({unwind})"));
        (self.unwound)(unwind)
    }

    async fn failed(&mut self, error: RuntimeError) -> Result<u64, RuntimeError> {
        self.log.push(format!("failed({})", error.message()));
        self.recover.take().ok_or(error)
    }
}

fn host(next: Vec<Enter>) -> anyhow::Result<(Asyncify, Host)> {
    let mut store = Store::default();
    let module = Module::new(&store, WAT)?;
    let env = FunctionEnv::new(
        &mut store,
        Script {
            next,
            ..Script::default()
        },
    );
    let imports = imports! {
        "env" => { "enter" => Function::new_typed_with_env(&mut store, &env, enter) },
    };
    let instance = Instance::new(&mut store, &module, &imports)?;
    let asyncify = Asyncify::from_instance(&store, &instance)?;
    let exports = &instance.exports;
    let host = Host {
        env,
        run: exports.get_function("run")?.clone(),
        stop_unwind: asyncify.stop_unwind_function(),
        start_rewind: asyncify.start_rewind_function(),
        state: exports.get_global("state")?.clone(),
        rewound: exports.get_global("rewound")?.clone(),
        unwound: |unwind| {
            Ok(Unwound::Rewind {
                header: unwind.into(),
            })
        },
        recover: None,
        log: Vec::new(),
        store,
    };
    Ok((asyncify, host))
}

/// The futures of these hosts are ready at once.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the host does not wait"),
    }
}

fn call(asyncify: &Asyncify, host: &mut Host) -> Result<Box<[Value]>, RuntimeError> {
    let run = host.run.clone();
    block_on(asyncify.call_with(host, &run, &[]))
}

#[test]
fn a_call_without_an_unwind_is_one_call() -> anyhow::Result<()> {
    let (asyncify, mut host) = host(vec![])?;
    assert_eq!(call(&asyncify, &mut host)?.to_vec(), [Value::I32(1)]);
    assert_eq!(host.log, ["run[]"]);
    Ok(())
}

#[test]
fn an_unwind_is_stopped_handled_and_rewound_into_the_function() -> anyhow::Result<()> {
    let (asyncify, mut host) = host(vec![Enter::Unwind(2048), Enter::Unwind(1024)])?;
    assert_eq!(call(&asyncify, &mut host)?.to_vec(), [Value::I32(3)]);
    assert_eq!(
        host.log,
        [
            "run[]",
            "stop_unwind[]",
            "unwound(1024)",
            "start_rewind[I32(1024)]",
            "run[]",
            "stop_unwind[]",
            "unwound(2048)",
            "start_rewind[I32(2048)]",
            "run[]",
        ]
    );
    assert_eq!(host.rewound.get(&mut host.store), Value::I32(2048));
    Ok(())
}

#[test]
fn finish_ends_the_call_with_the_guest_unwound() -> anyhow::Result<()> {
    let (asyncify, mut host) = host(vec![Enter::Unwind(1024)])?;
    host.unwound = |_| Ok(Unwound::Finish);
    assert_eq!(call(&asyncify, &mut host)?.to_vec(), [Value::I32(1)]);
    assert_eq!(host.log, ["run[]", "stop_unwind[]", "unwound(1024)"]);
    Ok(())
}

#[test]
fn an_error_of_the_host_ends_the_call() -> anyhow::Result<()> {
    let (asyncify, mut host) = host(vec![Enter::Unwind(1024)])?;
    host.unwound = |_| Err(RuntimeError::new("no room"));
    let error = call(&asyncify, &mut host).unwrap_err();
    assert_eq!(error.message(), "no room");
    assert_eq!(host.log, ["run[]", "stop_unwind[]", "unwound(1024)"]);
    Ok(())
}

#[test]
fn a_failed_call_ends_the_call_unless_the_host_rewinds() -> anyhow::Result<()> {
    let (asyncify, mut failing) = host(vec![Enter::Fail("first")])?;
    let error = call(&asyncify, &mut failing).unwrap_err();
    assert_eq!(error.message(), "first");
    assert_eq!(failing.log, ["run[]", "failed(first)"]);

    let (asyncify, mut host) = host(vec![Enter::Fail("jump")])?;
    host.recover = Some(4096);
    assert_eq!(call(&asyncify, &mut host)?.to_vec(), [Value::I32(2)]);
    assert_eq!(
        host.log,
        ["run[]", "failed(jump)", "start_rewind[I32(4096)]", "run[]"]
    );
    Ok(())
}

#[test]
fn a_header_that_does_not_fit_the_pointer_width_ends_the_call() -> anyhow::Result<()> {
    let (asyncify, mut host) = host(vec![Enter::Fail("jump")])?;
    host.recover = Some(u64::from(u32::MAX) + 1);
    assert!(call(&asyncify, &mut host).is_err());
    assert_eq!(host.log, ["run[]", "failed(jump)"]);
    Ok(())
}

/// A host that makes the two control calls itself, as typed calls.
struct TypedHost(Host);

impl AsyncifyHost for TypedHost {
    type Unwind = u32;

    async fn invoke(
        &mut self,
        function: &Function,
        args: &[Value],
    ) -> Result<Box<[Value]>, RuntimeError> {
        self.0.invoke(function, args).await
    }

    async fn take_unwind(&mut self) -> Result<Option<u32>, RuntimeError> {
        self.0.take_unwind().await
    }

    async fn unwound(&mut self, unwind: u32) -> Result<Unwound, RuntimeError> {
        self.0.unwound(unwind).await
    }

    async fn stop_unwind(&mut self, asyncify: &Asyncify) -> Result<(), RuntimeError> {
        self.0.log.push("typed stop_unwind".to_string());
        asyncify.stop_unwind_typed().call(&mut self.0.store)
    }

    async fn start_rewind(&mut self, asyncify: &Asyncify, header: u64) -> Result<(), RuntimeError> {
        self.0.log.push(format!("typed start_rewind({header})"));
        match asyncify.start_rewind_typed() {
            HeaderFunction::Ptr32(function) => function.call(&mut self.0.store, header as i32),
            HeaderFunction::Ptr64(function) => function.call(&mut self.0.store, header as i64),
        }
    }
}

#[test]
fn a_host_can_make_the_control_calls_itself() -> anyhow::Result<()> {
    let (asyncify, host) = host(vec![Enter::Unwind(1024)])?;
    let mut host = TypedHost(host);
    let run = host.0.run.clone();
    let results = block_on(asyncify.call_with(&mut host, &run, &[]))?;
    assert_eq!(results.to_vec(), [Value::I32(2)]);
    assert_eq!(
        host.0.log,
        [
            "run[]",
            "typed stop_unwind",
            "unwound(1024)",
            "typed start_rewind(1024)",
            "run[]",
        ]
    );
    assert_eq!(host.0.rewound.get(&mut host.0.store), Value::I32(1024));
    Ok(())
}
