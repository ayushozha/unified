#![cfg(any(feature = "cranelift", feature = "llvm", feature = "singlepass"))]

use std::sync::{Arc, Mutex};

use wasmer_engine::sys::NativeEngineExt as _;
use wasmer_engine::{CompileError, Engine};
use wasmer_types::{CompilationProgress, UserAbort};

#[cfg(feature = "singlepass")]
#[test]
fn test_module_compilation_progress_singlepass() {
    let compiler = wasmer_engine::sys::Singlepass::default();
    let engine: wasmer_engine::Engine = wasmer_engine::sys::EngineBuilder::new(compiler)
        .engine()
        .into();
    test_module_compilation_progress(engine);
}

#[cfg(feature = "singlepass")]
#[test]
fn test_module_compilation_abort_singlepass() {
    let compiler = wasmer_engine::sys::Cranelift::default();
    let engine: wasmer_engine::Engine = wasmer_engine::sys::EngineBuilder::new(compiler)
        .engine()
        .into();
    test_module_compilation_abort(engine);
}

#[cfg(feature = "cranelift")]
#[test]
fn test_module_compilation_progress_cranelift() {
    let compiler = wasmer_engine::sys::Cranelift::default();
    let engine: wasmer_engine::Engine = wasmer_engine::sys::EngineBuilder::new(compiler)
        .engine()
        .into();
    test_module_compilation_progress(engine);
}

#[cfg(feature = "cranelift")]
#[test]
fn test_module_compilation_abort_cranelift() {
    let compiler = wasmer_engine::sys::Cranelift::default();
    let engine: wasmer_engine::Engine = wasmer_engine::sys::EngineBuilder::new(compiler)
        .engine()
        .into();
    test_module_compilation_abort(engine);
}

#[cfg(feature = "llvm")]
#[test]
fn test_module_compilation_progress_llvm() {
    let compiler = wasmer_engine::sys::LLVM::default();
    let engine: wasmer_engine::Engine = wasmer_engine::sys::EngineBuilder::new(compiler)
        .engine()
        .into();
    test_module_compilation_progress(engine);
}

#[cfg(feature = "llvm")]
#[test]
fn test_module_compilation_abort_llvm() {
    let compiler = wasmer_engine::sys::LLVM::default();
    let engine: wasmer_engine::Engine = wasmer_engine::sys::EngineBuilder::new(compiler)
        .engine()
        .into();
    test_module_compilation_abort(engine);
}

const SIMPLE_WAT: &str = r#"(module
  (import "env" "div" (func $div (param i32 i32) (result i32)))
  (func (export "add") (param i32 i32) (result i32)
    local.get 0
    local.get 1
    i32.add)
  (func (export "sub") (param i32 i32) (result i32)
    local.get 0
    local.get 1
    i32.sub)
) "#;

fn test_module_compilation_progress(engine: Engine) {
    let items = Arc::new(Mutex::new(Vec::<CompilationProgress>::new()));

    let cb = wasmer_types::CompilationProgressCallback::new({
        let items = items.clone();
        move |p| {
            items.lock().unwrap().push(p);
            Ok(())
        }
    });
    let _module = engine
        .new_module_with_progress(SIMPLE_WAT.as_bytes(), cb)
        .unwrap();

    let last = items
        .lock()
        .unwrap()
        .last()
        .expect("expected at least one progress item")
        .clone();

    // LLVM/Cranelift compiler uses bitcode size for the total.
    const TOTAL_STEPS: u64 = 2014;
    assert_eq!(last.phase_step_count(), Some(TOTAL_STEPS));
    assert_eq!(last.phase_step(), Some(TOTAL_STEPS));
}

fn test_module_compilation_abort(engine: Engine) {
    let reason = "my reason";
    let cb = wasmer_types::CompilationProgressCallback::new(move |_p| Err(UserAbort::new(reason)));
    let err = engine
        .new_module_with_progress(SIMPLE_WAT.as_bytes(), cb)
        .expect_err("should fail");

    match err {
        CompileError::Aborted(e) => {
            assert_eq!(e.reason(), reason)
        }
        other => {
            panic!("expected CompileError::Aborted, got {:?}", other);
        }
    }
}

#[cfg(all(feature = "cranelift", feature = "wat", not(target_arch = "wasm32")))]
#[test]
fn cranelift_trampoline_progress_can_reenter_and_abort_on_the_caller() {
    // SIMPLE_WAT has just one imported function. Its final trampoline reports
    // progress on the caller, as it did before the private pool optimization.
    let caller = std::thread::current().id();
    let cb = wasmer_types::CompilationProgressCallback::new(move |p| {
        if p.phase_name() == Some("cranelift::functions") && p.phase_step() == p.phase_step_count()
        {
            assert_eq!(std::thread::current().id(), caller);
            let nested = Engine::from(wasmer_engine::sys::Cranelift::new());
            wasmer_engine::Module::new(&nested, SIMPLE_WAT).expect("nested compilation");
            return Err(UserAbort::new("stop at the last trampoline"));
        }
        Ok(())
    });
    let engine = Engine::from(wasmer_engine::sys::Cranelift::new());
    let error = engine
        .new_module_with_progress(SIMPLE_WAT.as_bytes(), cb)
        .expect_err("the final abort must be reported");
    assert!(
        matches!(error, CompileError::Aborted(e) if e.reason() == "stop at the last trampoline")
    );
    wasmer_engine::Module::new(&engine, SIMPLE_WAT).expect("retry after cancellation");
}

#[cfg(all(feature = "cranelift", feature = "wat", not(target_arch = "wasm32")))]
#[test]
fn private_trampolines_keep_dynamic_imports_and_fuel_traps() -> anyhow::Result<()> {
    use std::num::NonZero;
    use wasmer_engine::{Function, Instance, Module, Store, Type, Value, imports};
    use wasmer_types::TrapCode;

    let source = r#"(module
        (import "env" "id" (func $id (param i32) (result i32)))
        (func (export "run") (result i32) i32.const 42 call $id))"#;
    for width in [1, 2] {
        let mut config = wasmer_engine::sys::Cranelift::new();
        config.num_threads(NonZero::new(width).unwrap());
        config.enable_fuel_metering(true);
        config.enable_host_interrupts(true);
        let mut store = Store::new(Engine::from(config));
        assert!(Module::new(&store, "(module (func (result i64) i32.const 0))").is_err());
        let module = Module::new(&store, source)?;
        let id = Function::new(&mut store, ([Type::I32], [Type::I32]), |args| {
            Ok(args.to_vec())
        });
        let instance = Instance::new(&mut store, &module, &imports! { "env" => { "id" => id } })?;
        let run = instance.exports.get_function("run")?;
        store.set_fuel(0);
        let err = run.call(&mut store, &[]).expect_err("fuel exhausted");
        assert_eq!(err.to_trap(), Some(TrapCode::OutOfFuel));
        store.set_fuel(100);
        assert_eq!(&*run.call(&mut store, &[])?, &[Value::I32(42)]);
        assert!(store.consumed_fuel() > 0);
    }
    Ok(())
}
