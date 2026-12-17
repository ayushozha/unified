use macro_wasmer_engine_test::engine_test;
#[cfg(feature = "js")]
use wasm_bindgen_test::*;

use wasmer_engine::*;

#[engine_test]
fn global_new() -> Result<(), String> {
    let mut store = Store::default();
    let global = Global::new(&mut store, Value::I32(10)).map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        global.ty(&store),
        GlobalType {
            ty: Type::I32,
            mutability: Mutability::Const
        }
    );
    assert_eq!(global.get(&mut store), Value::I32(10));

    let global_mut = Global::new_mut(&mut store, Value::F32(10.0)).map_err(|e| format!("{e:?}"))?;
    assert_eq!(
        global_mut.ty(&store),
        GlobalType {
            ty: Type::F32,
            mutability: Mutability::Var
        }
    );
    assert_eq!(global_mut.get(&mut store), Value::F32(10.0));

    Ok(())
}

#[engine_test]
fn global_get() -> Result<(), String> {
    let mut store = Store::default();

    let global_i32 = Global::new(&mut store, Value::I32(10)).map_err(|e| format!("{e:?}"))?;
    assert_eq!(global_i32.get(&mut store), Value::I32(10));

    // 64-bit values are not yet fully supported in some versions of Node
    #[cfg(feature = "sys")]
    {
        let global_i64 = Global::new(&mut store, Value::I64(20)).map_err(|e| format!("{e:?}"))?;
        assert_eq!(global_i64.get(&mut store), Value::I64(20));
    }

    let global_f32 = Global::new(&mut store, Value::F32(10.0)).map_err(|e| format!("{e:?}"))?;
    assert_eq!(global_f32.get(&mut store), Value::F32(10.0));

    // 64-bit values are not yet fully supported in some versions of Node
    #[cfg(feature = "sys")]
    {
        let global_f64 = Global::new(&mut store, Value::F64(20.0)).map_err(|e| format!("{e:?}"))?;
        assert_eq!(global_f64.get(&mut store), Value::F64(20.0));
    }

    Ok(())
}

#[engine_test]
fn global_set() -> Result<(), String> {
    let mut store = Store::default();
    let global_i32 = Global::new(&mut store, Value::I32(10)).map_err(|e| format!("{e:?}"))?;
    // Set on a constant should error
    assert_eq!(
        global_i32.set(&mut store, Value::I32(20)),
        Err(GlobalError::Immutable)
    );

    let global_i32_mut =
        Global::new_mut(&mut store, Value::I32(10)).map_err(|e| format!("{e:?}"))?;
    // Set on different type should error
    let mismatch = GlobalError::TypeMismatch {
        expected: Type::I32,
        found: Type::I64,
    };
    assert_eq!(
        global_i32_mut.set(&mut store, Value::I64(20)),
        Err(mismatch.clone())
    );

    // A host function can return the error as a `RuntimeError`, which still
    // tells what it is. The JavaScript backend puts `user: ` before the
    // message of such an error.
    let error = RuntimeError::from(mismatch.clone());
    assert_eq!(error.downcast_ref::<GlobalError>(), Some(&mismatch));
    assert!(error.message().ends_with(&mismatch.to_string()));

    // Set on same type should succeed
    global_i32_mut
        .set(&mut store, Value::I32(20))
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(global_i32_mut.get(&mut store), Value::I32(20));

    Ok(())
}

/// Asserts that `result` is the error a value of another store is refused
/// with.
fn assert_cross_store(result: Result<Global, GlobalError>) {
    assert_eq!(result.unwrap_err(), GlobalError::DifferentStores);
}

#[engine_test]
fn global_new_funcref() -> Result<(), String> {
    let mut store = Store::default();

    // Without `async`, `js` cannot tell the store of a function.
    #[cfg(any(not(feature = "js"), feature = "async"))]
    {
        let mut other_store = Store::default();
        let foreign = Function::new_typed(&mut other_store, || {});
        let foreign = || Value::FuncRef(Some(foreign.clone()));
        assert_cross_store(Global::new(&mut store, foreign()));
        assert_cross_store(Global::new_mut(&mut store, foreign()));
    }

    let f = Function::new_typed(&mut store, || 7i32);
    let global = Global::new(&mut store, Value::FuncRef(Some(f.clone())));
    let global_mut = Global::new_mut(&mut store, Value::FuncRef(Some(f)));

    // `js` has no global of a reference yet: that is an error too.
    #[cfg(feature = "js")]
    assert!(global.is_err() && global_mut.is_err());

    #[cfg(not(feature = "js"))]
    for (global, mutability) in [(global, Mutability::Const), (global_mut, Mutability::Var)] {
        let global = global.map_err(|e| format!("{e:?}"))?;
        let ty = Type::FuncRef;
        assert_eq!(global.ty(&store), GlobalType { ty, mutability });

        // The default v8 backend cannot read a function back from a global.
        #[cfg(not(feature = "v8-default"))]
        {
            let Value::FuncRef(Some(f)) = global.get(&mut store) else {
                return Err("global.get does not match `FuncRef(Some(..))`!".into());
            };
            let results = f.call(&mut store, &[]).map_err(|e| format!("{e:?}"))?;
            assert_eq!(*results, [Value::I32(7)]);
        }
    }

    Ok(())
}

// The function is never looked up as an export before Wasm stores it.
#[engine_test]
fn table_get_keeps_type_of_exported_function() -> Result<(), String> {
    let mut store = Store::default();
    let module = Module::new(
        &store,
        r#"(module
            (table (export "table") 1 funcref)
            (elem declare func $f)
            (func $f (export "f") (param i32) (result i32) local.get 0)
            (func (export "store") (table.set (i32.const 0) (ref.func $f))))"#,
    )
    .map_err(|e| format!("{e:?}"))?;
    let instance =
        Instance::new(&mut store, &module, &Imports::new()).map_err(|e| format!("{e:?}"))?;
    let store_f = instance
        .exports
        .get_function("store")
        .map_err(|e| format!("{e:?}"))?;
    store_f
        .call(&mut store, &[])
        .map_err(|e| format!("{e:?}"))?;
    let table = instance
        .exports
        .get_table("table")
        .map_err(|e| format!("{e:?}"))?;

    let Some(Value::FuncRef(Some(function))) = table.get(&mut store, 0) else {
        return Err("table.get does not match `FuncRef(Some(..))`!".into());
    };
    assert_eq!(
        function.ty(&store),
        FunctionType::new(vec![Type::I32], vec![Type::I32])
    );

    Ok(())
}

#[engine_test]
#[cfg_attr(
    feature = "v8-default",
    ignore = "extern refs are not supported by the default v8 backend"
)]
fn global_new_externref() -> Result<(), String> {
    let mut store = Store::default();
    let mut other_store = Store::default();

    let foreign = ExternRef::new(&mut other_store, 0u32);
    let foreign = || Value::ExternRef(Some(foreign.clone()));
    assert_cross_store(Global::new(&mut store, foreign()));
    assert_cross_store(Global::new_mut(&mut store, foreign()));

    // Only `sys` can create an exception.
    #[cfg(feature = "sys")]
    {
        let tag = Tag::new(&mut other_store, []).unwrap();
        let foreign = Exception::new(&mut other_store, &tag, &[]).unwrap();
        let foreign = Value::ExceptionRef(Some(foreign));
        assert_cross_store(Global::new(&mut store, foreign));
    }

    let extern_ref = ExternRef::new(&mut store, 1u32);
    let own = || Value::ExternRef(Some(extern_ref.clone()));
    let global = Global::new(&mut store, own());
    let global_mut = Global::new_mut(&mut store, own());

    // `js` has no global of a reference yet: that is an error too.
    #[cfg(feature = "js")]
    assert!(global.is_err() && global_mut.is_err());

    #[cfg(not(feature = "js"))]
    for (global, mutability) in [(global, Mutability::Const), (global_mut, Mutability::Var)] {
        let global = global.map_err(|e| format!("{e:?}"))?;
        let ty = Type::ExternRef;
        assert_eq!(global.ty(&store), GlobalType { ty, mutability });
        let Value::ExternRef(Some(value)) = global.get(&mut store) else {
            return Err("global.get does not match `ExternRef(Some(..))`!".into());
        };
        assert_eq!(value.downcast::<u32>(&store), Some(&1u32));
    }

    Ok(())
}

/// `js` has no global of a reference or of a `v128` yet, and the engine
/// refuses the number it passes for an `i64`: each is an error, not a panic.
#[cfg(feature = "js")]
#[wasm_bindgen_test]
fn global_new_refuses_what_js_cannot_create() {
    let mut store = Store::default();
    for value in [Value::FuncRef(None), Value::V128(7), Value::I64(20)] {
        assert!(Global::new(&mut store, value.clone()).is_err());
        assert!(Global::new_mut(&mut store, value).is_err());
    }
}

#[engine_test]
fn table_new() -> Result<(), String> {
    let mut store = Store::default();
    let table_type = TableType::new(Type::FuncRef, 0, None);
    let f = Function::new_typed(&mut store, || {});
    let table = Table::new(&mut store, table_type, Value::FuncRef(Some(f)))
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(table.ty(&store), table_type);

    // Anyrefs not yet supported
    // let table_type = TableType {
    //     ty: Type::ExternRef,
    //     minimum: 0,
    //     maximum: None,
    // };
    // let table = Table::new(&store, table_type, Value::ExternRef(ExternRef::Null)).map_err(|e| format!("{e:?}"))?;
    // assert_eq!(*table.ty(), table_type);

    Ok(())
}

#[engine_test]
fn table_get() -> Result<(), String> {
    // Tables are not yet fully supported in Wasm
    // This test was marked as #[ignore] on -sys, which is why it is commented out.

    //    let mut store = Store::default();
    //    let table_type = TableType {
    //        ty: Type::FuncRef,
    //        minimum: 0,
    //        maximum: Some(1),
    //    };
    //    let f = Function::new_typed(&mut store, |num: i32| num + 1);
    //    let table = Table::new(&mut store, table_type, Value::FuncRef(Some(f)))
    //        .map_err(|e| format!("{e:?}"))?;
    //    assert_eq!(table.ty(&mut store), table_type);
    //    let _elem = table.get(&mut store, 0).unwrap();
    //    assert_eq!(elem.funcref().unwrap(), f);

    Ok(())
}

/// The error `result` is.
fn table_error<T>(result: Result<T, TableError>) -> TableError {
    result.err().expect("an error")
}

/// The signature mismatch `result` is refused for.
fn type_mismatch<T>(result: Result<T, TableError>) -> FunctionTypeError {
    match table_error(result) {
        TableError::FunctionType(error) => error,
        error => panic!("not a signature mismatch: {error}"),
    }
}

#[engine_test]
fn table_get_typed_function() -> Result<(), String> {
    let mut store = Store::default();
    let wat = r#"(module
  (table (export "table") 3 funcref)
  (func $nullary)
  (func $double (param i32) (result i32) (i32.mul (local.get 0) (i32.const 2)))
  (elem (i32.const 0) $nullary $double))"#;
    let module = Module::new(&store, wat).map_err(|e| format!("{e:?}"))?;
    let instance =
        Instance::new(&mut store, &module, &imports! {}).map_err(|e| format!("{e:?}"))?;
    let table = instance
        .exports
        .get_table("table")
        .map_err(|e| format!("{e:?}"))?;

    // A function that takes and returns nothing.
    let nullary: TypedFunction<(), ()> = table
        .get_typed_function(&mut store, 0)
        .map_err(|e| format!("{e:?}"))?;
    nullary.call(&mut store).map_err(|e| format!("{e:?}"))?;

    // A function of another signature.
    let double: TypedFunction<i32, i32> = table
        .get_typed_function(&mut store, 1)
        .map_err(|e| format!("{e:?}"))?;
    assert_eq!(double.call(&mut store, 21).unwrap(), 42);

    // Neither is given with a signature that is not its own: the error tells
    // the signature of the function, and the one it was asked as.
    let nullary_ty = FunctionType::new(vec![], vec![]);
    let double_ty = FunctionType::new(vec![Type::I32], vec![Type::I32]);
    let arguments = type_mismatch(table.get_typed_function::<i32, i32>(&mut store, 0));
    assert_eq!(arguments.expected, nullary_ty);
    assert_eq!(arguments.found, double_ty);
    let arguments = type_mismatch(table.get_typed_function::<(), i32>(&mut store, 1));
    assert_eq!(arguments.expected, double_ty);
    assert_eq!(arguments.found, FunctionType::new(vec![], vec![Type::I32]));
    let results = type_mismatch(table.get_typed_function::<i32, ()>(&mut store, 1));
    assert_eq!(results.expected, double_ty);
    assert_eq!(results.found, FunctionType::new(vec![Type::I32], vec![]));
    let both = type_mismatch(table.get_typed_function::<(), ()>(&mut store, 1));
    assert_eq!(both.expected, double_ty);
    assert_eq!(both.found, nullary_ty);
    let message = both.to_string();
    assert!(message.contains("[I32] -> [I32]"), "{message}");
    // The table gives the mismatch its own message.
    assert_eq!(TableError::from(both).to_string(), message);

    // A null element, and indices past the end of the table.
    let null = table_error(table.get_typed_function::<(), ()>(&mut store, 2));
    assert_eq!(null, TableError::NullElement { index: 2 });
    for index in [3, u32::MAX] {
        let outside = table_error(table.get_typed_function::<(), ()>(&mut store, index));
        let size = 3;
        assert_eq!(
            outside,
            TableError::OutOfBounds {
                index,
                len: 1,
                size
            }
        );
    }

    // A host function can return the error as a `RuntimeError`, which still
    // tells what it is.
    let error = RuntimeError::from(null.clone());
    assert_eq!(error.downcast_ref::<TableError>(), Some(&null));

    Ok(())
}

#[engine_test]
#[cfg_attr(
    feature = "v8-default",
    ignore = "extern refs are not supported by the default v8 backend"
)]
fn table_get_typed_function_needs_a_table_of_functions() -> Result<(), String> {
    let mut store = Store::default();
    let ty = TableType::new(Type::ExternRef, 1, None);
    let table = Table::new(&mut store, ty, Value::ExternRef(None)).map_err(|e| format!("{e:?}"))?;

    let error = table_error(table.get_typed_function::<(), ()>(&mut store, 0));
    let expected = Type::ExternRef;
    let found = Type::FuncRef;
    assert_eq!(error, TableError::TypeMismatch { expected, found });

    Ok(())
}

/// JavaScript does not tell the signature of a WebAssembly function. Wasmer
/// knows the ones of a module's element segments, and not the ones of what a
/// guest stores in a table as it runs.
#[cfg(feature = "js")]
#[wasm_bindgen_test]
fn js_table_get_typed_function_does_not_guess_a_signature() {
    let mut store = Store::default();
    let wat = r#"(module
  (table (export "table") 4 funcref)
  (func $nullary)
  (func $double (param i32) (result i32) (i32.mul (local.get 0) (i32.const 2)))
  (func $late_nullary)
  (func $late_double (param i32) (result i32) (i32.mul (local.get 0) (i32.const 2)))
  (elem (i32.const 0) $nullary $double)
  (elem declare func $late_nullary $late_double)
  (func (export "store_late")
    (table.set 0 (i32.const 2) (ref.func $late_nullary))
    (table.set 0 (i32.const 3) (ref.func $late_double))))"#;
    let module = Module::new(&store, wat).unwrap();
    let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let table = instance.exports.get_table("table").unwrap();
    let store_late = instance.exports.get_function("store_late").unwrap();
    store_late.call(&mut store, &[]).unwrap();

    let is_unknown = |error: TableError| {
        let unknown = matches!(&error, TableError::Unsupported(m) if m.contains("is unknown"));
        assert!(unknown, "{error:?}");
    };
    for index in [2, 3] {
        // Not even with the signature the function has.
        is_unknown(table_error(
            table.get_typed_function::<(), ()>(&mut store, index),
        ));
        is_unknown(table_error(
            table.get_typed_function::<i32, i32>(&mut store, index),
        ));

        // `get` gives the function as a `() -> ()` one, whatever it is, which
        // `typed` then takes its word for...
        let Some(Value::FuncRef(Some(guessed))) = table.get(&mut store, index) else {
            panic!("the table has no function at {index}");
        };
        assert_eq!(guessed.ty(&store), FunctionType::new([], []));
        assert!(guessed.typed::<(), ()>(&store).is_ok());
        // ... and that guess does not become the signature of the function.
        is_unknown(table_error(
            table.get_typed_function::<(), ()>(&mut store, index),
        ));
    }

    // A function known to be a `() -> ()` one is told from those.
    let nullary: TypedFunction<(), ()> = table.get_typed_function(&mut store, 0).unwrap();
    nullary.call(&mut store).unwrap();
    let double: TypedFunction<i32, i32> = table.get_typed_function(&mut store, 1).unwrap();
    assert_eq!(double.call(&mut store, 21).unwrap(), 42);
}

/// A table of functions never holds a plain JavaScript function: the engine
/// refuses one. In a table of references it is a value, not a function.
#[cfg(feature = "js")]
#[wasm_bindgen_test]
fn js_table_get_typed_function_gives_no_plain_javascript_function() {
    use wasm_bindgen::JsCast;
    use wasmer_engine::js::AsJs;

    let mut store = Store::default();
    let plain: js_sys::Function = js_sys::Object::new().constructor();

    let ty = TableType::new(Type::FuncRef, 1, None);
    let functions = Table::new(&mut store, ty, Value::FuncRef(None)).unwrap();
    let js_functions: js_sys::WebAssembly::Table = functions.as_jsvalue(&store).unchecked_into();
    assert!(js_functions.set(0, &plain).is_err());
    let error = table_error(functions.get_typed_function::<(), ()>(&mut store, 0));
    assert_eq!(error, TableError::NullElement { index: 0 });

    let ty = TableType::new(Type::ExternRef, 1, None);
    let references = Table::new(&mut store, ty, Value::ExternRef(None)).unwrap();
    let js_references: js_sys::WebAssembly::Table = references.as_jsvalue(&store).unchecked_into();
    js_references.set_raw(0, &plain).unwrap();
    let error = table_error(references.get_typed_function::<(), ()>(&mut store, 0));
    let expected = Type::ExternRef;
    let found = Type::FuncRef;
    assert_eq!(error, TableError::TypeMismatch { expected, found });
}

#[engine_test]
#[cfg_attr(
    feature = "v8-default",
    ignore = "extern refs are not supported by the default v8 backend"
)]
fn table_set() -> Result<(), String> {
    // Table set not yet tested
    #[cfg(feature = "sys")]
    {
        let mut store = Store::default();

        let table_type = TableType::new(Type::ExternRef, 1, None);
        let extern_ref = ExternRef::new(&mut store, 0u32);
        let table = Table::new(
            &mut store,
            table_type,
            Value::ExternRef(Some(extern_ref.clone())),
        )
        .map_err(|e| format!("{e:?}"))?;
        assert_eq!(table.ty(&store), table_type);

        let v = table.get(&mut store, 0);
        assert!(v.is_some());

        let v = v.unwrap();

        let v = if let Value::ExternRef(Some(ext)) = v {
            ext.downcast::<u32>(&store)
        } else {
            return Err("table.get does not match `ExternRef(Some(..))`!".into());
        };

        let v = v.unwrap();
        assert_eq!(*v, 0u32);

        let extern_ref = ExternRef::new(&mut store, 1u32);
        table
            .set(&mut store, 0, Value::ExternRef(Some(extern_ref)))
            .map_err(|e| e.to_string())?;

        let v = table.get(&mut store, 0);
        assert!(v.is_some());
        let v = v.unwrap();

        let v = if let Value::ExternRef(Some(ext)) = v {
            ext.downcast::<u32>(&store)
        } else {
            return Err("table.get does not match `ExternRef(Some(..))`!".into());
        };

        assert!(v.is_some());
        let v = v.unwrap();
        assert_eq!(*v, 1u32);

        let extern_ref = ExternRef::new(&mut store, 2u32);
        table
            .set(&mut store, 0, Value::ExternRef(Some(extern_ref)))
            .map_err(|e| e.to_string())?;

        let v = table.get(&mut store, 0);
        assert!(v.is_some());
        let v = v.unwrap();

        let v = if let Value::ExternRef(Some(ext)) = v {
            ext.downcast::<u32>(&store)
        } else {
            return Err("table.get does not match `ExternRef(Some(..))`!".into());
        };

        assert!(v.is_some());
        let v = v.unwrap();
        assert_eq!(*v, 2u32);
    }

    Ok(())
}

#[engine_test]
#[cfg_attr(
    feature = "v8-default",
    ignore = "function refs are not supported by the default v8 backend"
)]
fn table_grow() -> Result<(), String> {
    // Tables are not yet fully supported in Wasm
    #[cfg(feature = "sys")]
    {
        let mut store = Store::default();
        let table_type = TableType::new(Type::FuncRef, 0, Some(10));
        let f = Function::new_typed(&mut store, |num: i32| num + 1);
        let table = Table::new(&mut store, table_type, Value::FuncRef(Some(f.clone())))
            .map_err(|e| format!("{e:?}"))?;

        let old_len = table.grow(&mut store, 1, Value::FuncRef(Some(f.clone())));
        assert_eq!(0, old_len.unwrap());
        let old_len = table.grow(&mut store, 1, Value::FuncRef(Some(f.clone())));
        assert_eq!(1, old_len.unwrap());

        // Growing to a bigger maximum should return None
        let old_len = table.grow(&mut store, 12, Value::FuncRef(Some(f.clone())));
        assert!(old_len.is_err());

        let old_len = table
            .grow(&mut store, 5, Value::FuncRef(Some(f)))
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(old_len, 2);
    }

    Ok(())
}

#[engine_test]
fn table_copy() -> Result<(), String> {
    // `Table::copy` is unimplemented on js, and returns an error on v8: this
    // needs the default store to be a `sys` one.
    #[cfg(all(feature = "sys", not(feature = "v8-default")))]
    {
        let mut store = Store::default();
        let table_type = TableType::new(Type::ExternRef, 1, Some(1));
        // Three tables, so that a copy between two of them can reach the one
        // next to either, and one of them is the last in the store.
        let tables = (1..=3u32)
            .map(|n| {
                let value = Value::ExternRef(Some(ExternRef::new(&mut store, n)));
                Table::new(&mut store, table_type, value).map_err(|e| format!("{e:?}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let read = |store: &mut Store| -> Vec<u32> {
            tables
                .iter()
                .map(|table| match table.get(store, 0) {
                    Some(Value::ExternRef(Some(ext))) => *ext.downcast::<u32>(store).unwrap(),
                    other => panic!("unexpected table element: {other:?}"),
                })
                .collect()
        };
        let copy = |store: &mut Store, dst: usize, src: usize| {
            Table::copy(store, &tables[dst], 0, &tables[src], 0, 1).map_err(|e| format!("{e:?}"))
        };

        // From an earlier table to a later one.
        copy(&mut store, 1, 0)?;
        assert_eq!(read(&mut store), [1, 1, 3]);
        // From a later table to an earlier one.
        copy(&mut store, 0, 2)?;
        assert_eq!(read(&mut store), [3, 1, 3]);
        // Into the last table in the store.
        copy(&mut store, 2, 1)?;
        assert_eq!(read(&mut store), [3, 1, 1]);
    }

    Ok(())
}

#[engine_test]
fn table_fill() -> Result<(), String> {
    // The default v8 backend has no extern refs, and a js table only takes
    // the functions that Wasm exports: this needs the default store to be a
    // `sys` one.
    #[cfg(all(feature = "sys", not(feature = "v8-default")))]
    {
        let mut store = Store::default();
        let table_type = TableType::new(Type::ExternRef, 4, Some(4));
        let number = |store: &mut Store, n: u32| Value::ExternRef(Some(ExternRef::new(store, n)));
        let zero = number(&mut store, 0);
        let table = Table::new(&mut store, table_type, zero).map_err(|e| format!("{e:?}"))?;
        let read = |store: &mut Store| -> Vec<u32> {
            (0..4)
                .map(|index| match table.get(store, index) {
                    Some(Value::ExternRef(Some(ext))) => *ext.downcast::<u32>(store).unwrap(),
                    other => panic!("unexpected table element: {other:?}"),
                })
                .collect()
        };

        let seven = number(&mut store, 7);
        table
            .fill(&mut store, 1, seven.clone(), 2)
            .map_err(|e| format!("{e:?}"))?;
        assert_eq!(read(&mut store), [0, 7, 7, 0]);

        // Nothing to fill at the end of the table is in bounds.
        table
            .fill(&mut store, 4, seven.clone(), 0)
            .map_err(|e| format!("{e:?}"))?;

        // A range that ends after the table sets none of its elements.
        let nine = number(&mut store, 9);
        assert!(table.fill(&mut store, 3, nine.clone(), 2).is_err());
        assert!(table.fill(&mut store, 5, nine.clone(), 0).is_err());
        assert!(table.fill(&mut store, u32::MAX, nine, 2).is_err());
        assert_eq!(read(&mut store), [0, 7, 7, 0]);

        // A value the table cannot hold, and one of another store.
        assert!(table.fill(&mut store, 0, Value::FuncRef(None), 1).is_err());
        let mut other_store = Store::default();
        let foreign = number(&mut other_store, 1);
        assert!(table.fill(&mut store, 0, foreign, 1).is_err());
        assert_eq!(read(&mut store), [0, 7, 7, 0]);
    }

    Ok(())
}

#[engine_test]
fn table_errors_tell_their_cause() -> Result<(), String> {
    // As `table_fill`: this needs the default store to be a `sys` one.
    #[cfg(all(feature = "sys", not(feature = "v8-default")))]
    {
        let mut store = Store::default();
        let table_type = TableType::new(Type::ExternRef, 2, Some(3));
        let null = || Value::ExternRef(None);
        let table = Table::new(&mut store, table_type, null()).map_err(|e| format!("{e:?}"))?;

        // A value that is not of the type of the elements.
        let mismatch = |found| TableError::TypeMismatch {
            expected: Type::ExternRef,
            found,
        };
        assert_eq!(
            Table::new(&mut store, table_type, Value::FuncRef(None)).err(),
            Some(mismatch(Type::FuncRef))
        );
        assert_eq!(
            table.set(&mut store, 0, Value::I32(1)),
            Err(mismatch(Type::I32))
        );
        assert_eq!(
            table.grow(&mut store, 1, Value::FuncRef(None)),
            Err(mismatch(Type::FuncRef))
        );

        // An index after the table.
        assert_eq!(
            table.set(&mut store, 2, null()),
            Err(TableError::OutOfBounds {
                index: 2,
                len: 1,
                size: 2
            })
        );
        assert_eq!(
            Table::copy(&mut store, &table, 1, &table, 0, 2),
            Err(TableError::OutOfBounds {
                index: 1,
                len: 2,
                size: 2
            })
        );

        // More elements than the maximum of the table.
        assert_eq!(
            table.grow(&mut store, 2, null()),
            Err(TableError::CouldNotGrow {
                current: 2,
                delta: 2
            })
        );
        assert_eq!(table.grow(&mut store, 1, null()), Ok(2));

        // A value, and a table, of another store.
        let mut other_store = Store::default();
        let foreign = Value::ExternRef(Some(ExternRef::new(&mut other_store, 1u32)));
        assert_eq!(
            table.set(&mut store, 0, foreign),
            Err(TableError::DifferentStores)
        );
        let foreign_table =
            Table::new(&mut other_store, table_type, null()).map_err(|e| format!("{e:?}"))?;
        assert_eq!(
            Table::copy(&mut store, &table, 0, &foreign_table, 0, 1),
            Err(TableError::DifferentStores)
        );

        // A host function can return the error as a `RuntimeError`, which
        // still tells what it is.
        let error = RuntimeError::from(TableError::DifferentStores);
        assert_eq!(
            error.downcast_ref::<TableError>(),
            Some(&TableError::DifferentStores)
        );
    }

    Ok(())
}

#[engine_test]
fn exports_give_tags() -> Result<(), String> {
    let mut store = Store::default();
    let tag = Tag::new(&mut store, [Type::I32]).map_err(|e| format!("{e:?}"))?;
    let global = Global::new(&mut store, Value::I32(1)).map_err(|e| format!("{e:?}"))?;

    let mut exports = Exports::new();
    exports.insert("tag", tag.clone());
    exports.insert("global", global);

    assert_eq!(exports.get_tag("tag").map_err(|e| format!("{e:?}"))?, &tag);
    assert!(matches!(
        exports.get_tag("global"),
        Err(ExportError::IncompatibleType)
    ));
    assert!(matches!(
        exports.get_tag("missing"),
        Err(ExportError::Missing(_))
    ));

    let tags: Vec<_> = exports.iter().tags().collect();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].0, "tag");
    assert_eq!(tags[0].1, &tag);

    Ok(())
}

#[engine_test]
fn memory_new() -> Result<(), String> {
    let mut store = Store::default();
    let memory_type = MemoryType::new(0, Some(10), false).map_err(|err| err.to_string())?;
    let memory = Memory::new(&mut store, memory_type).map_err(|e| format!("{e:?}"))?;
    assert_eq!(memory.view(&store).size(), Pages::ZERO);
    assert_eq!(memory.ty(&store), memory_type);
    Ok(())
}

#[test]
#[cfg(feature = "v8")]
fn memory_ty_round_trips_in_v8() -> Result<(), String> {
    let engine: Engine = wasmer_engine::v8::V8::new().into();
    let mut store = Store::new(engine);

    let max = Pages::try_from_pages(2).map_err(|err| err.to_string())?;
    for memory_type in [
        MemoryType::new(Pages::ONE, None, false).unwrap(),
        MemoryType::new(Pages::ONE, Some(max), false).unwrap(),
        MemoryType::new(Pages::ONE, Some(max), true).unwrap(),
    ] {
        let memory = Memory::new(&mut store, memory_type).map_err(|e| format!("{e:?}"))?;
        assert_eq!(memory.ty(&store), memory_type);
    }

    Ok(())
}

#[engine_test]
fn memory_grow() -> Result<(), String> {
    let mut store = Store::default();
    let pages = |count| Pages::try_from_pages(count).map_err(|err| err.to_string());
    let min = pages(10)?;
    let desc = MemoryType::new(min, Some(pages(16)?), false).unwrap();
    let memory = Memory::new(&mut store, desc).map_err(|e| format!("{e:?}"))?;
    assert_eq!(memory.view(&store).size(), min);

    let result = memory
        .grow(&mut store, pages(2)?)
        .map_err(|err| err.to_string())?;
    assert_eq!(result, min);
    assert_eq!(memory.view(&store).size().pages(), 12);

    let result = memory.grow(&mut store, min);
    assert_eq!(
        result,
        Err(MemoryError::CouldNotGrow {
            current: pages(12)?,
            attempted_delta: min,
        })
    );

    // JS will never give BadMemory unless V8 is broken somehow
    #[cfg(feature = "sys")]
    {
        let bad_desc = MemoryType::new(pages(15)?, Some(min), false).unwrap();
        let bad_result = Memory::new(&mut store, bad_desc);
        assert!(matches!(bad_result, Err(MemoryError::InvalidMemory { .. })));
    }

    Ok(())
}

#[engine_test]
fn function_new() -> Result<(), String> {
    let mut store = Store::default();
    let function = Function::new_typed(&mut store, || {});
    assert_eq!(function.ty(&store), FunctionType::new(vec![], vec![]));
    let function = Function::new_typed(&mut store, |_a: i32| {});
    assert_eq!(
        function.ty(&store),
        FunctionType::new(vec![Type::I32], vec![])
    );
    let function = Function::new_typed(&mut store, |_a: i32, _b: i64, _c: f32, _d: f64| {});
    assert_eq!(
        function.ty(&store),
        FunctionType::new(vec![Type::I32, Type::I64, Type::F32, Type::F64], vec![])
    );
    let function = Function::new_typed(&mut store, || -> i32 { 1 });
    assert_eq!(
        function.ty(&store),
        FunctionType::new(vec![], vec![Type::I32])
    );
    let function = Function::new_typed(&mut store, || -> (i32, i64, f32, f64) { (1, 2, 3.0, 4.0) });
    assert_eq!(
        function.ty(&store),
        FunctionType::new(vec![], vec![Type::I32, Type::I64, Type::F32, Type::F64])
    );
    Ok(())
}

#[engine_test]
fn function_new_env() -> Result<(), String> {
    let mut store = Store::default();
    #[derive(Clone)]
    struct MyEnv {}

    let my_env = MyEnv {};
    let env = FunctionEnv::new(&mut store, my_env);
    let function = Function::new_typed_with_env(&mut store, &env, |_env: FunctionEnvMut<MyEnv>| {});
    assert_eq!(function.ty(&store), FunctionType::new(vec![], vec![]));
    let function =
        Function::new_typed_with_env(&mut store, &env, |_env: FunctionEnvMut<MyEnv>, _a: i32| {});
    assert_eq!(
        function.ty(&store),
        FunctionType::new(vec![Type::I32], vec![])
    );
    let function = Function::new_typed_with_env(
        &mut store,
        &env,
        |_env: FunctionEnvMut<MyEnv>, _a: i32, _b: i64, _c: f32, _d: f64| {},
    );
    assert_eq!(
        function.ty(&store),
        FunctionType::new(vec![Type::I32, Type::I64, Type::F32, Type::F64], vec![])
    );
    let function =
        Function::new_typed_with_env(&mut store, &env, |_env: FunctionEnvMut<MyEnv>| -> i32 { 1 });
    assert_eq!(
        function.ty(&store),
        FunctionType::new(vec![], vec![Type::I32])
    );
    let function = Function::new_typed_with_env(
        &mut store,
        &env,
        |_env: FunctionEnvMut<MyEnv>| -> (i32, i64, f32, f64) { (1, 2, 3.0, 4.0) },
    );
    assert_eq!(
        function.ty(&store),
        FunctionType::new(vec![], vec![Type::I32, Type::I64, Type::F32, Type::F64])
    );
    Ok(())
}

#[engine_test]
fn function_new_dynamic() -> Result<(), String> {
    let mut store = Store::default();

    // Using &FunctionType signature
    let function_type = FunctionType::new(vec![], vec![]);
    let function = Function::new(
        &mut store,
        &function_type,
        |_values: &[Value]| unimplemented!(),
    );
    assert_eq!(function.ty(&store), function_type);
    let function_type = FunctionType::new(vec![Type::I32], vec![]);
    let function = Function::new(
        &mut store,
        &function_type,
        |_values: &[Value]| unimplemented!(),
    );
    assert_eq!(function.ty(&store), function_type);
    let function_type = FunctionType::new(vec![Type::I32, Type::I64, Type::F32, Type::F64], vec![]);
    let function = Function::new(
        &mut store,
        &function_type,
        |_values: &[Value]| unimplemented!(),
    );
    assert_eq!(function.ty(&store), function_type);
    let function_type = FunctionType::new(vec![], vec![Type::I32]);
    let function = Function::new(
        &mut store,
        &function_type,
        |_values: &[Value]| unimplemented!(),
    );
    assert_eq!(function.ty(&store), function_type);
    let function_type = FunctionType::new(vec![], vec![Type::I32, Type::I64, Type::F32, Type::F64]);
    let function = Function::new(
        &mut store,
        &function_type,
        |_values: &[Value]| unimplemented!(),
    );
    assert_eq!(function.ty(&store), function_type);

    // V8 does not support V128 through its wasm_c_api bindings.
    #[cfg(not(feature = "v8"))]
    {
        // Using array signature
        let function_type = ([Type::V128], [Type::I32, Type::F32, Type::F64]);
        let function = Function::new(
            &mut store,
            function_type,
            |_values: &[Value]| unimplemented!(),
        );
        assert_eq!(function.ty(&store).params(), [Type::V128]);
        assert_eq!(
            function.ty(&store).results(),
            [Type::I32, Type::F32, Type::F64]
        );
    }

    Ok(())
}

#[engine_test]
fn function_new_dynamic_env() -> Result<(), String> {
    let mut store = Store::default();
    #[derive(Clone)]
    struct MyEnv {}
    let my_env = MyEnv {};
    let env = FunctionEnv::new(&mut store, my_env);

    // Using &FunctionType signature
    let function_type = FunctionType::new(vec![], vec![]);
    let function = Function::new_with_env(
        &mut store,
        &env,
        &function_type,
        |_env: FunctionEnvMut<MyEnv>, _values: &[Value]| unimplemented!(),
    );
    assert_eq!(function.ty(&store), function_type);
    let function_type = FunctionType::new(vec![Type::I32], vec![]);
    let function = Function::new_with_env(
        &mut store,
        &env,
        &function_type,
        |_env: FunctionEnvMut<MyEnv>, _values: &[Value]| unimplemented!(),
    );
    assert_eq!(function.ty(&store), function_type);
    let function_type = FunctionType::new(vec![Type::I32, Type::I64, Type::F32, Type::F64], vec![]);
    let function = Function::new_with_env(
        &mut store,
        &env,
        &function_type,
        |_env: FunctionEnvMut<MyEnv>, _values: &[Value]| unimplemented!(),
    );
    assert_eq!(function.ty(&store), function_type);
    let function_type = FunctionType::new(vec![], vec![Type::I32]);
    let function = Function::new_with_env(
        &mut store,
        &env,
        &function_type,
        |_env: FunctionEnvMut<MyEnv>, _values: &[Value]| unimplemented!(),
    );
    assert_eq!(function.ty(&store), function_type);
    let function_type = FunctionType::new(vec![], vec![Type::I32, Type::I64, Type::F32, Type::F64]);
    let function = Function::new_with_env(
        &mut store,
        &env,
        &function_type,
        |_env: FunctionEnvMut<MyEnv>, _values: &[Value]| unimplemented!(),
    );
    assert_eq!(function.ty(&store), function_type);

    // V8 does not support V128 through its wasm_c_api bindings.
    #[cfg(not(feature = "v8"))]
    {
        // Using array signature
        let function_type = ([Type::V128], [Type::I32, Type::F32, Type::F64]);
        let function = Function::new_with_env(
            &mut store,
            &env,
            function_type,
            |_env: FunctionEnvMut<MyEnv>, _values: &[Value]| unimplemented!(),
        );
        assert_eq!(function.ty(&store).params(), [Type::V128]);
        assert_eq!(
            function.ty(&store).results(),
            [Type::I32, Type::F32, Type::F64]
        );
    }
    Ok(())
}

#[engine_test]
fn exception_new_checks_its_arguments() -> Result<(), String> {
    let mut store = Store::default();
    let tag = Tag::new(&mut store, [Type::I32]).map_err(|e| format!("{e:?}"))?;

    // The default store is a `sys` one.
    #[cfg(all(feature = "sys", not(feature = "v8-default")))]
    {
        let exception = Exception::new(&mut store, &tag, &[Value::I32(1)]);
        assert_eq!(exception.unwrap().payload(&mut store), vec![Value::I32(1)]);

        // The payload must have one value of each parameter's type: the
        // error tells the types of both.
        let payloads: [&[Value]; 3] = [&[], &[Value::I32(1), Value::I32(2)], &[Value::I64(1)]];
        for payload in payloads {
            let mismatch = ExceptionError::PayloadMismatch {
                expected: vec![Type::I32],
                found: payload.iter().map(Value::ty).collect(),
            };
            let error = Exception::new(&mut store, &tag, payload).unwrap_err();
            assert_eq!(error, mismatch);
        }

        // The tag and the references of the payload must be of the store.
        let mut other = Store::default();
        let foreign_tag = Tag::new(&mut other, [Type::I32]).unwrap();
        assert_eq!(
            Exception::new(&mut store, &foreign_tag, &[Value::I32(1)]).unwrap_err(),
            ExceptionError::DifferentStores
        );
        let ref_tag = Tag::new(&mut store, [Type::ExternRef]).unwrap();
        let foreign = Value::ExternRef(Some(ExternRef::new(&mut other, 0u32)));
        assert_eq!(
            Exception::new(&mut store, &ref_tag, &[foreign]).unwrap_err(),
            ExceptionError::DifferentStores
        );

        // A host function can return the error as a `RuntimeError`, which
        // still tells what it is.
        let error = Exception::new(&mut store, &tag, &[]).unwrap_err();
        let runtime_error = RuntimeError::from(error.clone());
        assert_eq!(runtime_error.downcast_ref::<ExceptionError>(), Some(&error));
    }

    // Only `sys` has exceptions: other default stores refuse them.
    #[cfg(not(all(feature = "sys", not(feature = "v8-default"))))]
    assert!(matches!(
        Exception::new(&mut store, &tag, &[Value::I32(1)]),
        Err(ExceptionError::Unsupported(_))
    ));

    // `js` has tags of numbers only.
    #[cfg(feature = "js")]
    {
        let error = Tag::new(&mut store, [Type::ExternRef]).unwrap_err();
        assert!(matches!(error, TagError::Unsupported(_)), "{error:?}");
        let runtime_error = RuntimeError::from(error.clone());
        assert_eq!(runtime_error.downcast_ref::<TagError>(), Some(&error));
    }

    Ok(())
}

#[engine_test]
fn dynamic_functions_are_refused_as_funcrefs() -> anyhow::Result<()> {
    // A dynamic host function of `sys` has no code that a funcref can point
    // to: everything that would give one to WebAssembly refuses it. The
    // default store is a `sys` one.
    #[cfg(all(feature = "sys", not(feature = "v8-default")))]
    {
        let mut store = Store::default();
        let dynamic = Function::new(&mut store, FunctionType::new([], []), |_| Ok(vec![]));
        let typed = Function::new_typed(&mut store, || {});
        let funcref = |f: &Function| Value::FuncRef(Some(f.clone()));

        let table_type = TableType::new(Type::FuncRef, 1, None);
        assert!(Table::new(&mut store, table_type, funcref(&dynamic)).is_err());
        let table = Table::new(&mut store, table_type, funcref(&typed))?;
        assert!(table.set(&mut store, 0, funcref(&dynamic)).is_err());
        assert!(table.grow(&mut store, 1, funcref(&dynamic)).is_err());

        assert!(Global::new(&mut store, funcref(&dynamic)).is_err());
        let global = Global::new_mut(&mut store, funcref(&typed))?;
        assert!(global.set(&mut store, funcref(&dynamic)).is_err());

        let tag = Tag::new(&mut store, [Type::FuncRef])?;
        assert!(matches!(
            Exception::new(&mut store, &tag, &[funcref(&dynamic)]),
            Err(ExceptionError::Unsupported(_))
        ));

        let module = Module::new(
            &store,
            r#"(module
                (import "env" "get" (func $get (result funcref)))
                (func (export "take") (param funcref))
                (func (export "get") (result funcref) call $get))"#,
        )?;
        let given = dynamic.clone();
        let get = Function::new(
            &mut store,
            FunctionType::new([], [Type::FuncRef]),
            move |_| Ok(vec![Value::FuncRef(Some(given.clone()))]),
        );
        let instance = Instance::new(&mut store, &module, &imports! { "env" => { "get" => get } })?;

        let take = instance.exports.get_function("take")?;
        assert!(take.call(&mut store, &[funcref(&dynamic)]).is_err());
        take.call(&mut store, &[funcref(&typed)])?;
        let take: TypedFunction<Option<Function>, ()> = take.typed(&store)?;
        assert!(take.call(&mut store, Some(dynamic.clone())).is_err());

        // A host function that returns one traps.
        let get = instance.exports.get_function("get")?;
        assert!(get.call(&mut store, &[]).is_err());
    }

    Ok(())
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn table_final_owner_round_trip() {
    let mut store = Store::default();
    let ty = TableType::new(Type::ExternRef, 1, Some(2));
    for n in 0..64_u32 {
        let value = ExternRef::new(&mut store, n);
        let table = Table::new(&mut store, ty, Value::ExternRef(Some(value))).unwrap();
        store.reclaim();
        assert_eq!(store.object_stats().live_extern_objs, 1);
        let other = ExternRef::new(&mut store, !n);
        let Some(Value::ExternRef(Some(read))) = table.get(&mut store, 0) else {
            panic!("missing table value");
        };
        assert_eq!(read.downcast::<u32>(&store), Some(&n));
        assert_eq!(other.downcast::<u32>(&store), Some(&!n));
        drop(table);
        store.reclaim();
        assert_eq!(read.downcast::<u32>(&store), Some(&n));
        drop((read, other));
        store.reclaim();
        let stats = store.object_stats();
        assert_eq!(stats.live_extern_objs, 0);
        assert_eq!(stats.live_tables, 0);
        assert!(stats.capacity_extern_objs <= 2);
    }
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn table_final_owner_function_is_callable() {
    let mut store = Store::default();
    let ty = TableType::new(Type::FuncRef, 1, Some(1));
    let func = Function::new_typed(&mut store, |x: i32| x + 4);
    let table = Table::new(&mut store, ty, Value::FuncRef(Some(func))).unwrap();
    store.reclaim();
    assert_eq!(store.object_stats().live_functions, 1);
    let Some(Value::FuncRef(Some(read))) = table.get(&mut store, 0) else {
        panic!("missing function");
    };
    drop(table);
    store.reclaim();
    assert_eq!(
        read.typed::<i32, i32>(&store)
            .unwrap()
            .call(&mut store, 10)
            .unwrap(),
        14
    );
    drop(read);
    store.reclaim();
    assert_eq!(store.object_stats().live_functions, 0);
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn table_final_owner_dropped_without_a_read_reclaims() {
    let mut store = Store::default();
    let ty = TableType::new(Type::ExternRef, 1, Some(1));
    let table = Table::new(&mut store, ty, Value::ExternRef(None)).unwrap();
    for n in 0..64 {
        let value = ExternRef::new(&mut store, n);
        table
            .set(&mut store, 0, Value::ExternRef(Some(value)))
            .unwrap();
        store.reclaim();
        assert_eq!(store.object_stats().live_extern_objs, 1);
    }
    drop(table);
    store.reclaim();
    assert_eq!(store.object_stats().live_extern_objs, 0);
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn copied_externref_lives_through_each_owner() {
    let mut store = Store::default();
    let ty = TableType::new(Type::ExternRef, 1, Some(1));
    let original = ExternRef::new(&mut store, 51u32);
    let global = Global::new_mut(&mut store, Value::ExternRef(Some(original.clone()))).unwrap();
    let a = Table::new(&mut store, ty, Value::ExternRef(Some(original))).unwrap();
    let b = Table::new(&mut store, ty, Value::ExternRef(None)).unwrap();
    Table::copy(&mut store, &b, 0, &a, 0, 1).unwrap();
    store.reclaim();
    drop(a);
    store.reclaim();
    assert_eq!(store.object_stats().live_extern_objs, 1);
    b.fill(&mut store, 0, Value::ExternRef(None), 1).unwrap();
    store.reclaim();
    assert_eq!(store.object_stats().live_extern_objs, 1);
    global.set(&mut store, Value::ExternRef(None)).unwrap();
    let next = ExternRef::new(&mut store, 123u32);
    assert_eq!(store.object_stats().live_extern_objs, 1);
    assert_eq!(store.object_stats().capacity_extern_objs, 1);
    assert_eq!(next.downcast::<u32>(&store), Some(&123u32));
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn replacing_by_copy_releases_only_the_overwritten_root() {
    let mut store = Store::default();
    let ty = TableType::new(Type::ExternRef, 2, Some(2));
    let first = ExternRef::new(&mut store, 1u32);
    let a = Table::new(&mut store, ty, Value::ExternRef(Some(first))).unwrap();
    let second = ExternRef::new(&mut store, 2u32);
    let b = Table::new(&mut store, ty, Value::ExternRef(Some(second))).unwrap();
    store.reclaim();
    assert_eq!(store.object_stats().live_extern_objs, 2);
    Table::copy(&mut store, &b, 0, &a, 0, 1).unwrap();
    store.reclaim();
    assert_eq!(store.object_stats().live_extern_objs, 2);
    Table::copy(&mut store, &b, 1, &b, 0, 1).unwrap();
    let extra = ExternRef::new(&mut store, 3u32);
    assert_eq!(store.object_stats().live_extern_objs, 2);
    drop((a, b, extra));
    store.reclaim();
    assert_eq!(store.object_stats().live_extern_objs, 0);
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn exception_reference_survives_table_reclamation() {
    let mut store = Store::default();
    let tag = Tag::new(&mut store, [Type::ExternRef]).unwrap();
    let object = ExternRef::new(&mut store, 17u32);
    let exception =
        Exception::new(&mut store, &tag, &[Value::ExternRef(Some(object.clone()))]).unwrap();
    let table = Table::new(
        &mut store,
        TableType::new(Type::ExternRef, 1, Some(1)),
        Value::ExternRef(Some(object)),
    )
    .unwrap();
    drop(table);
    store.reclaim();
    assert_eq!(store.object_stats().live_extern_objs, 1);
    let values = exception.payload(&mut store);
    let [Value::ExternRef(Some(read))] = values.as_slice() else {
        panic!("missing reference");
    };
    assert_eq!(read.downcast::<u32>(&store), Some(&17));
    drop(values);
    store.reclaim();
    drop(exception);
    store.reclaim();
    assert_eq!(store.object_stats().live_extern_objs, 0);
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn fifty_thousand_table_writes_reuse_two_external_slots() {
    let mut store = Store::default();
    let table = Table::new(
        &mut store,
        TableType::new(Type::ExternRef, 1, Some(1)),
        Value::ExternRef(None),
    )
    .unwrap();
    for n in 0..50_000u32 {
        let value = ExternRef::new(&mut store, n);
        table
            .set(&mut store, 0, Value::ExternRef(Some(value)))
            .unwrap();
    }
    store.reclaim();
    let stats = store.object_stats();
    assert_eq!(stats.live_extern_objs, 1);
    assert!(
        stats.capacity_extern_objs <= 2,
        "grew to {} slots",
        stats.capacity_extern_objs
    );
    let Some(Value::ExternRef(Some(last))) = table.get(&mut store, 0) else {
        panic!("missing value");
    };
    assert_eq!(last.downcast::<u32>(&store), Some(&49_999));
    drop((last, table));
    store.reclaim();
    assert_eq!(store.object_stats().live_extern_objs, 0);
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn one_live_exception_does_not_retain_unrelated_table_values() {
    let mut store = Store::default();
    let tag = Tag::new(&mut store, [Type::ExternRef]).unwrap();
    let object = ExternRef::new(&mut store, 77u32);
    let exception = Exception::new(&mut store, &tag, &[Value::ExternRef(Some(object))]).unwrap();
    let table = Table::new(
        &mut store,
        TableType::new(Type::ExternRef, 1, Some(1)),
        Value::ExternRef(None),
    )
    .unwrap();
    for n in 0..1_024 {
        let value = ExternRef::new(&mut store, n);
        table
            .set(&mut store, 0, Value::ExternRef(Some(value)))
            .unwrap();
    }
    store.reclaim();
    let stats = store.object_stats();
    assert_eq!(stats.live_extern_objs, 2);
    assert!(
        stats.capacity_extern_objs <= 3,
        "grew to {} slots",
        stats.capacity_extern_objs
    );
    let values = exception.payload(&mut store);
    let [Value::ExternRef(Some(saved))] = values.as_slice() else {
        panic!("missing payload");
    };
    assert_eq!(saved.downcast::<u32>(&store), Some(&77));
    drop((values, exception, table));
    store.reclaim();
    assert_eq!(store.object_stats().live_extern_objs, 0);
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn scalar_exception_payload_is_not_a_reference() {
    let mut store = Store::default();
    let tag = Tag::new(&mut store, [Type::I32]).unwrap();
    let exception = Exception::new(&mut store, &tag, &[Value::I32(1)]).unwrap();
    drop(tag);
    store.reclaim();
    assert_eq!(store.object_stats().live_tags, 1);
    let object = ExternRef::new(&mut store, 11u32);
    let table = Table::new(
        &mut store,
        TableType::new(Type::ExternRef, 1, Some(1)),
        Value::ExternRef(Some(object)),
    )
    .unwrap();
    store.reclaim();
    drop(table);
    store.reclaim();
    assert_eq!(store.object_stats().live_extern_objs, 0);
    assert_eq!(exception.payload(&mut store), vec![Value::I32(1)]);
    drop(exception);
    store.reclaim();
    assert_eq!(store.object_stats().live_tags, 0);
}

#[cfg(all(
    feature = "sys",
    feature = "wat",
    feature = "cranelift",
    not(feature = "v8-default")
))]
#[test]
fn caught_guest_exceptions_release_the_tag_and_instance() {
    let mut store = Store::default();
    let module = Module::new(
        &store,
        r#"(module
          (tag $boom (param i32))
          (func (export "keep") (param i32) (result i32)
            (block $caught (result i32)
              (try_table (catch $boom $caught)
                (throw $boom (local.get 0)))
              (return (i32.const -1)))))"#,
    )
    .unwrap();
    let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let f = instance
        .exports
        .get_typed_function::<i32, i32>(&store, "keep")
        .unwrap();
    for i in 0..128 {
        assert_eq!(f.call(&mut store, i).unwrap(), i);
        store.reclaim();
    }
    drop((instance, f));
    store.reclaim();
    let stats = store.object_stats();
    assert_eq!(stats.live_exceptions, 0);
    assert!(stats.capacity_exceptions <= 1);
    assert_eq!(stats.live_instances, 0);
    assert_eq!(stats.live_tags, 0);
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn nested_exception_survives_in_a_global_until_replaced() {
    let mut store = Store::default();
    let leaf_tag = Tag::new(&mut store, [Type::ExternRef]).unwrap();
    let root_tag = Tag::new(
        &mut store,
        [Type::I32, Type::ExceptionRef, Type::ExceptionRef],
    )
    .unwrap();
    let object = ExternRef::new(&mut store, 42u32);
    let leaf = Exception::new(&mut store, &leaf_tag, &[Value::ExternRef(Some(object))]).unwrap();
    let root = Exception::new(
        &mut store,
        &root_tag,
        &[
            Value::I32(2),
            Value::ExceptionRef(None),
            Value::ExceptionRef(Some(leaf)),
        ],
    )
    .unwrap();
    let global = Global::new_mut(&mut store, Value::ExceptionRef(Some(root))).unwrap();
    drop((leaf_tag, root_tag));
    store.reclaim();
    assert_eq!(store.object_stats().live_exceptions, 2);
    assert_eq!(store.object_stats().live_extern_objs, 1);
    {
        let Value::ExceptionRef(Some(read)) = global.get(&mut store) else {
            panic!("expected outer exception");
        };
        let payload = read.payload(&mut store);
        let [
            Value::I32(2),
            Value::ExceptionRef(None),
            Value::ExceptionRef(Some(nested)),
        ] = payload.as_slice()
        else {
            panic!("missing nested exception");
        };
        let leaf = nested.payload(&mut store);
        let [Value::ExternRef(Some(saved))] = leaf.as_slice() else {
            panic!("missing nested payload");
        };
        assert_eq!(saved.downcast::<u32>(&store), Some(&42));
    }
    global.set(&mut store, Value::ExceptionRef(None)).unwrap();
    store.reclaim();
    let stats = store.object_stats();
    assert_eq!(stats.live_tags, 0);
    assert_eq!(stats.live_exceptions, 0);
    assert_eq!(stats.live_extern_objs, 0);
}

#[cfg(all(feature = "sys", not(feature = "v8-default")))]
#[test]
fn exception_retains_its_last_function_reference() {
    let mut store = Store::default();
    let tag = Tag::new(&mut store, [Type::FuncRef]).unwrap();
    let func = Function::new_typed(&mut store, |x: i32| x + 4);
    let exception = Exception::new(&mut store, &tag, &[Value::FuncRef(Some(func))]).unwrap();
    store.reclaim();
    assert_eq!(store.object_stats().live_functions, 1);
    {
        let payload = exception.payload(&mut store);
        let [Value::FuncRef(Some(read))] = payload.as_slice() else {
            panic!("expected a function");
        };
        assert_eq!(
            read.typed::<i32, i32>(&store)
                .unwrap()
                .call(&mut store, 10)
                .unwrap(),
            14
        );
    }
    drop(exception);
    store.reclaim();
    assert_eq!(store.object_stats().live_functions, 0);
}

#[cfg(all(
    feature = "sys",
    feature = "cranelift",
    feature = "wat",
    not(feature = "v8-default")
))]
#[test]
fn guest_saved_exception_can_be_rethrown_without_leaking_its_instance() {
    let mut store = Store::default();
    let module = Module::new(
        &store,
        r#"(module
        (tag $boom)
        (global $saved (mut exnref) (ref.null exn))
        (func (export "save")
          (block $caught (result exnref)
              (try_table (catch_all_ref $caught) (throw $boom))
              (return))
          (global.set $saved))
        (func (export "read") (result i32)
          (block $caught
            (try_table (catch $boom $caught)
               (throw_ref (global.get $saved)))
            (return (i32.const 0)))
          (i32.const 1)))"#,
    )
    .unwrap();
    let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let save = instance
        .exports
        .get_typed_function::<(), ()>(&store, "save")
        .unwrap();
    let read = instance
        .exports
        .get_typed_function::<(), i32>(&store, "read")
        .unwrap();
    for _ in 0..8 {
        save.call(&mut store).unwrap();
        store.reclaim();
        assert_eq!(store.object_stats().live_exceptions, 1);
        assert_eq!(read.call(&mut store).unwrap(), 1);
    }
    drop((instance, save, read));
    store.reclaim();
    let stats = store.object_stats();
    assert_eq!(stats.live_exceptions, 0);
    assert_eq!(stats.live_instances, 0);
    assert_eq!(stats.live_tags, 0);
}

#[cfg(all(
    feature = "sys",
    feature = "cranelift",
    feature = "wat",
    not(feature = "v8-default")
))]
#[test]
fn exception_keeps_an_exported_tag_without_its_instance() {
    let mut store = Store::default();
    let module = Module::new(&store, r#"(module (tag (export "tag") (param i32)))"#).unwrap();
    let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let tag = instance.exports.get_tag("tag").unwrap();
    let exception = Exception::new(&mut store, tag, &[Value::I32(19)]).unwrap();
    drop(instance);
    store.reclaim();
    assert_eq!(store.object_stats().live_instances, 0);
    assert_eq!(store.object_stats().live_tags, 1);
    let retained = exception.tag(&store);
    assert_eq!(exception.payload(&mut store), vec![Value::I32(19)]);
    drop(exception);
    store.reclaim();
    let later = Exception::new(&mut store, &retained, &[Value::I32(2)]).unwrap();
    assert_eq!(later.payload(&mut store), vec![Value::I32(2)]);
    drop((retained, later));
    store.reclaim();
    assert_eq!(store.object_stats().live_tags, 0);
}
