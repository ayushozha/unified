#![cfg(all(any(feature = "sys", feature = "v8"), not(target_arch = "wasm32")))]
//! Dynamic host functions receive their own arguments and return values
//! matching their signature on every call.

use wasmer_engine::{Function, FunctionType, RuntimeError, Store, Type, Value};

fn i32_to_i32() -> FunctionType {
    FunctionType::new(vec![Type::I32], vec![Type::I32])
}

fn assert_wrong_signature(what: &str, result: Result<Box<[Value]>, RuntimeError>) {
    let message = result.unwrap_err().message();
    assert!(message.contains("wrong signature"), "{what}: {message}");
}

#[test]
fn a_dynamic_function_returns_what_its_type_says() {
    let mut store = Store::default();
    let right = Function::new(&mut store, i32_to_i32(), |args| {
        Ok(vec![Value::I32(args[0].unwrap_i32() + 1)])
    });
    let wrong_type = Function::new(&mut store, i32_to_i32(), |_| Ok(vec![Value::I64(1)]));
    let too_few = Function::new(&mut store, i32_to_i32(), |_| Ok(vec![]));
    let too_many = Function::new(&mut store, i32_to_i32(), |_| {
        Ok(vec![Value::I32(1), Value::I32(2)])
    });

    let args = [Value::I32(7)];
    for _ in 0..2 {
        assert_eq!(right.call(&mut store, &args).unwrap()[0].unwrap_i32(), 8);
        assert_wrong_signature("wrong type", wrong_type.call(&mut store, &args));
        assert_wrong_signature("too few", too_few.call(&mut store, &args));
        assert_wrong_signature("too many", too_many.call(&mut store, &args));
    }
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn dynamic_arguments_keep_their_order_across_buffer_sizes() {
    let mut store = Store::default();
    // Nine inputs exceed the native inline capacity.
    for count in [0, 1, 2, 9] {
        let ty = FunctionType::new(vec![Type::I64; count], [Type::I64]);
        let run = Function::new(&mut store, ty, move |args| {
            assert_eq!(args.len(), count);
            let mut sum = 0;
            for (i, value) in args.iter().enumerate() {
                let n = value.unwrap_i64();
                assert_eq!(n, i as i64 + 1);
                sum += n;
            }
            Ok(vec![Value::I64(sum)])
        });
        assert!(run.call(&mut store, &[Value::I32(1)]).is_err());
        let inputs: Vec<_> = (1..=count).map(|i| Value::I64(i as i64)).collect();
        let result = run.call(&mut store, &inputs).unwrap();
        assert_eq!(result[0].unwrap_i64(), (count * (count + 1) / 2) as i64);
    }
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn a_nested_dynamic_call_preserves_the_outer_reference() {
    use wasmer_engine::{AsStoreRef, ExternRef, FunctionEnv};

    fn payload(store: &impl AsStoreRef, value: &Value) -> i32 {
        let reference = value.unwrap_externref().as_ref().unwrap();
        *reference.downcast::<i32>(store).unwrap()
    }

    let mut store = Store::default();
    let next = FunctionEnv::new(&mut store, None::<Function>);
    let run = Function::new_with_env(
        &mut store,
        &next,
        ([Type::ExternRef], [Type::ExternRef]),
        |mut env, args| {
            let nested = env.data_mut().take();
            if let Some(inner) = nested {
                assert_eq!(payload(&env, &args[0]), 11);
                let other = ExternRef::new(&mut env, 29_i32);
                let result = inner.call(&mut env, &[Value::ExternRef(Some(other))])?;
                assert_eq!(payload(&env, &result[0]), 29);
                assert_eq!(payload(&env, &args[0]), 11);
            }
            Ok(vec![args[0].clone()])
        },
    );
    *next.as_mut(&mut store) = Some(run.clone());
    let mut foreign = Store::default();
    let other = ExternRef::new(&mut foreign, 99_i32);
    assert!(
        run.call(&mut store, &[Value::ExternRef(Some(other))])
            .is_err()
    );
    assert!(next.as_ref(&store).is_some());

    let input = ExternRef::new(&mut store, 11_i32);
    let result = run
        .call(&mut store, &[Value::ExternRef(Some(input))])
        .unwrap();
    assert_eq!(payload(&store, &result[0]), 11);
    assert!(next.as_ref(&store).is_none());
    drop((result, run, next));
    store.reclaim();
    let stats = store.object_stats();
    assert_eq!(stats.live_extern_objs, 0);
    assert_eq!(stats.live_functions, 0);
    assert_eq!(stats.live_function_environments, 0);
}

#[cfg(feature = "async")]
#[test]
fn an_async_dynamic_function_returns_what_its_type_says() {
    let mut store = Store::default();
    let env = wasmer_engine::FunctionEnv::new(&mut store, ());
    let right = Function::new_async(
        &mut store,
        &env,
        i32_to_i32(),
        async |_: &mut wasmer_engine::AsyncEnv<()>, args: &[Value]| {
            let value = args[0].unwrap_i32();
            Ok(vec![Value::I32(value + 1)])
        },
    );
    let wrong_type = Function::new_async(
        &mut store,
        &env,
        i32_to_i32(),
        async |_: &mut wasmer_engine::AsyncEnv<()>, _: &[Value]| Ok(vec![Value::I64(1)]),
    );
    let too_few = Function::new_async(
        &mut store,
        &env,
        i32_to_i32(),
        async |_: &mut wasmer_engine::AsyncEnv<()>, _: &[Value]| Ok(vec![]),
    );
    let typed = Function::new_typed_async(
        &mut store,
        &env,
        async |_: &mut wasmer_engine::AsyncEnv<()>, value: i32| value + 1,
    );

    // Called synchronously, where a ready future completes in place...
    let args = [Value::I32(7)];
    assert_eq!(right.call(&mut store, &args).unwrap()[0].unwrap_i32(), 8);
    assert_wrong_signature("wrong type", wrong_type.call(&mut store, &args));
    assert_wrong_signature("too few", too_few.call(&mut store, &args));

    // ...and on a coroutine.
    let mut call = |function: &Function| {
        futures::executor::block_on(function.call_async(&mut store, &[Value::I32(7)]))
    };
    for _ in 0..2 {
        assert_eq!(call(&right).unwrap()[0].unwrap_i32(), 8);
        assert_eq!(call(&typed).unwrap()[0].unwrap_i32(), 8);
        assert_wrong_signature("wrong type", call(&wrong_type));
        assert_wrong_signature("too few", call(&too_few));
    }
}
