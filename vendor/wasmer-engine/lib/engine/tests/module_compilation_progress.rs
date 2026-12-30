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
    let compiler = wasmer_engine::sys::Singlepass::default();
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

#[cfg(all(feature = "cranelift", feature = "wat", not(target_arch = "wasm32")))]
#[test]
fn small_cranelift_pools_preserve_progress_validation_and_traps() {
    use std::num::NonZero;
    use wasmer_compiler::{CompilerConfig, DebugInfoLevel};
    use wasmer_engine::{Instance, Module, Store, imports};
    use wasmer_types::TrapCode;

    let division_frames = |limit| {
        let mut compiler = wasmer_engine::sys::Cranelift::new();
        compiler.num_threads(NonZero::new(limit).unwrap());
        compiler.debug_info_level(DebugInfoLevel::Source);
        let engine: Engine = compiler.into();
        test_module_compilation_abort(engine.clone());
        test_module_compilation_progress(engine.clone());

        let mut store = Store::new(engine);
        Module::new(&store, "(module)").unwrap();
        Module::new(&store, r#"(module (import "host" "f" (func)))"#).unwrap();
        assert!(Module::new(&store, "(module (func (result i32) f32.const 1))").is_err());

        let module = Module::new(
            &store,
            r#"(module (func (export "div") (param i32) (result i32)
                i32.const 42 local.get 0 i32.div_s))"#,
        )
        .unwrap();
        let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
        let div = instance
            .exports
            .get_typed_function::<i32, i32>(&store, "div")
            .unwrap();
        let error = div.call(&mut store, 0).unwrap_err();
        assert_eq!(error.trap_code(), Some(TrapCode::IntegerDivisionByZero));
        assert_eq!(div.call(&mut store, 2).unwrap(), 21);
        error
            .trace()
            .iter()
            .map(|frame| (frame.func_index(), frame.module_offset()))
            .collect::<Vec<_>>()
    };

    // A leaf division can lack an unwind frame on Darwin. Compare against
    // the unchanged single-worker path, including any source offsets.
    assert_eq!(division_frames(1), division_frames(8));
}

#[cfg(all(feature = "cranelift", feature = "wat", not(target_arch = "wasm32")))]
#[test]
fn a_small_cranelift_pool_keeps_both_guest_trap_frames() {
    use std::num::NonZero;
    use wasmer_engine::{Instance, Module, Store, imports};
    use wasmer_types::TrapCode;

    let mut compiler = wasmer_engine::sys::Cranelift::new();
    compiler.num_threads(NonZero::new(8).unwrap());
    let engine: Engine = compiler.into();
    let mut store = Store::new(engine);
    // As in artifact_lifetime, the caller needs the generated unwind records.
    let module = Module::new(
        &store,
        r#"(module
            (func (export "run") (result i32) i32.const 42)
            (func $leaf unreachable)
            (func (export "trap") call $leaf))"#,
    )
    .unwrap();
    let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let trap = instance
        .exports
        .get_typed_function::<(), ()>(&store, "trap")
        .unwrap();
    let error = trap.call(&mut store).unwrap_err();
    assert_eq!(error.trap_code(), Some(TrapCode::UnreachableCodeReached));
    assert_eq!(error.trace().len(), 2, "{error:?}");
    assert_eq!(error.trace()[0].func_index(), 1);
    assert_eq!(error.trace()[1].func_index(), 2);
}

#[cfg(all(feature = "cranelift", feature = "wat", not(target_arch = "wasm32")))]
#[test]
fn stage_width_preserves_progress_for_empty_modules_and_aliases() -> anyhow::Result<()> {
    use std::num::NonZero;
    use wasmer_engine::{Function, Instance, Store, imports};
    use wasmer_types::CompilationProgressCallback;

    let mut config = wasmer_engine::sys::Cranelift::new();
    config.num_threads(NonZero::new(8).unwrap());
    let engine = Engine::from(config);
    let compile = |source: &str| {
        let events = Arc::new(Mutex::new(Vec::new()));
        let observed = Arc::clone(&events);
        let callback = CompilationProgressCallback::new(move |p| {
            if p.phase_name() == Some("cranelift::functions") {
                observed.lock().unwrap().push(p);
            }
            Ok(())
        });
        let module = engine.new_module_with_progress(source.as_bytes(), callback)?;
        let info = module.info();
        let events = events.lock().unwrap();
        // Exactly one update per body, import trampoline and signature.
        assert_eq!(events.len(), info.functions.len() + info.signatures.len());
        // Concurrent callbacks may acquire the mutex out of step order.
        if let Some(last) = events.iter().max_by_key(|p| p.phase_step()) {
            assert_eq!(last.phase_step(), last.phase_step_count());
        }
        Ok::<_, CompileError>(module)
    };
    compile("(module)")?;
    compile("(module (func))")?;

    let source = r#"(module
        (type $sig (func (param i32) (result i32)))
        (import "host" "first" (func $first (type $sig)))
        (import "host" "second" (func $second (type $sig)))
        (func (export "run") (export "alias") (type $sig)
            local.get 0 call $first call $second))"#;
    let abort = CompilationProgressCallback::new(|_| Err(UserAbort::new("stop")));
    let err = engine
        .new_module_with_progress(source.as_bytes(), abort)
        .expect_err("abort");
    assert!(matches!(err, CompileError::Aborted(e) if e.reason() == "stop"));
    let module = compile(source)?;
    let mut store = Store::new(engine);
    let inc = Function::new_typed(&mut store, |n: i32| n.wrapping_add(1));
    let imports = imports! { "host" => { "first" => inc.clone(), "second" => inc } };
    let instance = Instance::new(&mut store, &module, &imports)?;
    for name in ["run", "alias"] {
        let run = instance
            .exports
            .get_typed_function::<i32, i32>(&store, name)?;
        assert_eq!(run.call(&mut store, 40)?, 42);
    }
    Ok(())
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
