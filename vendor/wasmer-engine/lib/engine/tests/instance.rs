use macro_wasmer_engine_test::engine_test;
#[cfg(feature = "js")]
use wasm_bindgen_test::*;

use wasmer_engine::*;

#[engine_test]
fn exports_work_after_multiple_instances_have_been_freed() -> Result<(), String> {
    let mut store = Store::default();
    let module = Module::new(
        &store,
        "
(module
  (type $sum_t (func (param i32 i32) (result i32)))
  (func $sum_f (type $sum_t) (param $x i32) (param $y i32) (result i32)
    local.get $x
    local.get $y
    i32.add)
  (export \"sum\" (func $sum_f)))
",
    )
    .map_err(|e| format!("{e:?}"))?;

    let imports = Imports::new();
    let instance = Instance::new(&mut store, &module, &imports).map_err(|e| format!("{e:?}"))?;
    let instance2 = instance.clone();
    let instance3 = instance.clone();

    // The function is cloned to “break” the connection with `instance`.
    let sum = instance
        .exports
        .get_function("sum")
        .map_err(|e| format!("{e:?}"))?
        .clone();

    drop(instance);
    drop(instance2);
    drop(instance3);

    // All instances have been dropped, but `sum` continues to work!
    assert_eq!(
        sum.call(&mut store, &[Value::I32(1), Value::I32(2)])
            .map_err(|e| format!("{e:?}"))?
            .into_vec(),
        vec![Value::I32(3)],
    );

    Ok(())
}

#[engine_test]
fn unit_native_function_env() -> Result<(), String> {
    let mut store = Store::default();

    #[derive(Clone, Debug)]
    struct Env {
        multiplier: u32,
    }

    fn imported_fn(env: FunctionEnvMut<Env>, args: &[Value]) -> Result<Vec<Value>, RuntimeError> {
        let value = env.data().multiplier * args[0].unwrap_i32() as u32;
        Ok(vec![Value::I32(value as _)])
    }

    // We create the environment
    let env = Env { multiplier: 3 };
    // We move the environment to the store, so it can be used by the `Function`
    let env = FunctionEnv::new(&mut store, env);

    let imported_signature = FunctionType::new(vec![Type::I32], vec![Type::I32]);
    let imported = Function::new_with_env(&mut store, &env, imported_signature, imported_fn);

    let expected = vec![Value::I32(12)].into_boxed_slice();
    let result = imported
        .call(&mut store, &[Value::I32(4)])
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(result, expected);

    Ok(())
}

#[cfg(all(
    feature = "sys",
    feature = "wat",
    any(feature = "cranelift", feature = "singlepass", feature = "llvm"),
    not(feature = "v8-default"),
    not(target_arch = "wasm32")
))]
mod native_imports {
    use super::*;
    use wasmer_types::ImportError;

    // The function number differs from its position in the imports.
    const GUEST: &str = r#"(module
        (import "h" "offset" (global i32))
        (import "h" "double" (func $double (param i32) (result i32)))
        (func (export "run") (param i32) (result i32)
            (i32.add (global.get 0) (call $double (local.get 0)))))"#;

    #[test]
    fn typed_and_dynamic_functions_link_and_run() {
        let mut store = Store::default();
        let module = Module::new(&store, GUEST).unwrap();
        let offset = Global::new(&mut store, Value::I32(4)).unwrap();
        let typed = Function::new_typed(&mut store, |x: i32| x * 2);
        let ty = FunctionType::new([Type::I32], [Type::I32]);
        let dynamic = Function::new(&mut store, ty, |args| {
            Ok(vec![Value::I32(args[0].unwrap_i32() * 2)])
        });
        for function in [typed, dynamic] {
            let imports = imports! {"h" => {"offset" => offset.clone(), "double" => function}};
            let instance = Instance::new(&mut store, &module, &imports).unwrap();
            let run = instance
                .exports
                .get_typed_function::<i32, i32>(&store, "run")
                .unwrap();
            assert_eq!(run.call(&mut store, 19).unwrap(), 42);
        }
    }

    #[test]
    fn bad_imports_report_the_expected_and_supplied_types() {
        let mut store = Store::default();
        let module = Module::new(&store, GUEST).unwrap();
        let expected = module.imports().nth(1).unwrap();
        let offset = Extern::Global(Global::new(&mut store, Value::I32(4)).unwrap());
        let wrong_arg = Function::new_typed(&mut store, |_: i64| 0_i32);
        let wrong_result = Function::new_typed(&mut store, |_: i32| 0_i64);
        for supplied in [wrong_arg.into(), wrong_result.into(), offset.clone()] {
            let ty = supplied.ty(&store);
            let error = Instance::new_by_index(&mut store, &module, &[offset.clone(), supplied])
                .unwrap_err();
            let InstantiationError::Link(LinkError::Import(
                ns,
                name,
                ImportError::IncompatibleType(want, got),
            )) = error
            else {
                panic!("unexpected error {error:?}");
            };
            assert_eq!(
                (ns.as_str(), name.as_str()),
                (expected.module(), expected.name())
            );
            assert_eq!(&want, expected.ty());
            assert_eq!(got, ty);
        }
        let error = Instance::new_by_index(&mut store, &module, &[offset]).unwrap_err();
        let InstantiationError::Link(LinkError::Import(ns, name, ImportError::UnknownImport(want))) =
            error
        else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(
            (ns.as_str(), name.as_str()),
            (expected.module(), expected.name())
        );
        assert_eq!(&want, expected.ty());
    }
}
