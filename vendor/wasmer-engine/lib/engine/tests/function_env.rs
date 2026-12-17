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
