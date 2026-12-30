use macro_wasmer_engine_test::engine_test;
#[cfg(feature = "js")]
use wasm_bindgen_test::wasm_bindgen_test;

use wasmer_engine::*;

#[engine_test]
fn data_and_store() -> Result<(), String> {
    let mut store = Store::default();
    let global_mut = Global::new_mut(&mut store, Value::I32(10)).unwrap();
    struct Env {
        value: i32,
        global: Global,
    }
    let env = FunctionEnv::new(
        &mut store,
        Env {
            value: 0i32,
            global: global_mut,
        },
    );
    let mut envmut = env.into_mut(&mut store);

    let global = envmut.data().global.clone();
    {
        let (data, store) = envmut.data_and_store();
        assert_eq!(
            data.global.ty(&store),
            GlobalType {
                ty: Type::I32,
                mutability: Mutability::Var
            }
        );
        data.value = 10;
    }
    assert_eq!(global.get(&mut envmut), Value::I32(10));
    let value = global.get(&mut envmut).unwrap_i32() + envmut.data().value;
    envmut.data_mut().value = value;

    global.set(&mut envmut, Value::I32(value)).unwrap();

    assert_eq!(global.get(&mut envmut), Value::I32(value));

    Ok(())
}

/// An environment replaced through the VM's objects with a value of another
/// type is refused by a `FunctionEnv` of the old type, instead of being read
/// as one.
#[cfg(all(
    feature = "sys",
    not(feature = "v8-default"),
    not(target_arch = "wasm32")
))]
#[test]
fn a_replaced_environment_is_refused() {
    use wasmer_engine::sys::vm::{StoreObject, VMFunctionEnvironment};

    let mut store = Store::default();
    let env = FunctionEnv::new(&mut store, 7u32);
    assert_eq!(*env.as_ref(&store), 7);
    for slot in VMFunctionEnvironment::list_mut(store.objects_mut().as_sys_mut()) {
        *slot = VMFunctionEnvironment::new(1u8);
    }
    let read = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| *env.as_ref(&store)));
    assert!(read.is_err());
}

#[cfg(all(
    feature = "sys",
    not(feature = "v8-default"),
    not(target_arch = "wasm32")
))]
#[test]
fn a_handle_taken_from_a_callback_keeps_the_environment_alive() {
    use std::sync::{Arc, Mutex};

    for dynamic in [false, true] {
        let mut store = Store::default();
        let state = FunctionEnv::new(&mut store, 13i32);
        let outside = Arc::new(Mutex::new(None));
        let save = outside.clone();
        let capture = move |mut env: FunctionEnvMut<'_, i32>, v: i32| {
            let mut alias = env.as_mut();
            *alias.data_mut() += v;
            *save.lock().unwrap() = Some(alias.as_ref());
            *env.data()
        };
        let callback = if dynamic {
            Function::new_with_env(
                &mut store,
                &state,
                ([Type::I32], [Type::I32]),
                move |view, args| Ok(vec![Value::I32(capture(view, args[0].unwrap_i32()))]),
            )
        } else {
            Function::new_typed_with_env(&mut store, &state, capture)
        };
        drop(state);
        let result = callback.call(&mut store, &[Value::I32(7)]).unwrap();
        assert_eq!(result[0].unwrap_i32(), 20);
        let saved = outside.lock().unwrap().take().unwrap();
        drop(callback);
        store.reclaim();
        assert_eq!(*saved.as_ref(&store), 20);
        *saved.as_mut(&mut store) = 21;
        assert_eq!(*saved.as_ref(&store), 21);
        drop(saved);
        store.reclaim();
        assert_eq!(store.object_stats().live_function_environments, 0);
    }
}

#[cfg(all(
    feature = "sys",
    feature = "wat",
    any(feature = "cranelift", feature = "singlepass", feature = "llvm"),
    not(feature = "v8-default"),
    not(target_arch = "wasm32")
))]
#[test]
fn recursive_callbacks_keep_their_environment_through_an_error_and_retry() {
    #[derive(Default)]
    struct State {
        next: Option<Function>,
        fail: bool,
        trace: Vec<i32>,
    }

    fn step(mut env: FunctionEnvMut<'_, State>, depth: i32) -> Result<i32, RuntimeError> {
        env.data_mut().trace.push(depth);
        let result = if depth > 0 {
            let next = env.data().next.clone().unwrap();
            next.call(&mut env.as_mut(), &[Value::I32(depth - 1)])
                .map(|values| values[0].unwrap_i32() + 1)
        } else if env.data().fail {
            Err(RuntimeError::new("nested callback failed"))
        } else {
            Ok(40)
        };
        env.data_mut().trace.push(-depth - 1);
        result
    }

    for dynamic in [false, true] {
        let mut store = Store::default();
        let state = FunctionEnv::new(&mut store, State::default());
        let callback = if dynamic {
            Function::new_with_env(
                &mut store,
                &state,
                ([Type::I32], [Type::I32]),
                |env, args| step(env, args[0].unwrap_i32()).map(|n| vec![Value::I32(n)]),
            )
        } else {
            Function::new_typed_with_env(&mut store, &state, step)
        };
        let module = Module::new(
            &store,
            r#"(module
                (import "host" "step" (func $step (param i32) (result i32)))
                (func (export "run") (param i32) (result i32) (call $step (local.get 0))))"#,
        )
        .unwrap();
        let imports = imports! { "host" => { "step" => callback.clone() } };
        let instance = Instance::new(&mut store, &module, &imports).unwrap();
        drop(imports);
        let guest = instance.exports.get_function("run").unwrap().clone();
        for entry in [callback, guest] {
            state.as_mut(&mut store).next = Some(entry.clone());
            for fail in [true, false] {
                let data = state.as_mut(&mut store);
                data.fail = fail;
                data.trace.clear();
                let result = entry.call(&mut store, &[Value::I32(2)]);
                if fail {
                    assert_eq!(result.unwrap_err().message(), "nested callback failed");
                } else {
                    assert_eq!(result.unwrap()[0].unwrap_i32(), 42);
                }
                assert_eq!(state.as_ref(&store).trace, [2, 1, 0, -1, -2, -3]);
            }
        }
        state.as_mut(&mut store).next = None;
        drop(instance);
        drop(state);
        store.reclaim();
        assert_eq!(store.object_stats().live_function_environments, 0);
    }
}
