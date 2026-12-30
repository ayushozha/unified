//! ARM64 frame selection and recovery. Exercise the normal engine API.
#![cfg(all(
    feature = "sys",
    feature = "cranelift",
    feature = "wat",
    not(feature = "v8-default")
))]
use wasmer_compiler::{CompilerConfig, DebugInfoLevel};
use wasmer_compiler_cranelift::Cranelift;
use wasmer_engine::sys::NativeEngineExt;
use wasmer_engine::{Engine, Instance, Module, Store, imports};
use wasmer_types::TrapCode;

#[test]
fn frame_policy_separates_cached_modules() {
    let regular = Engine::from(Cranelift::default()).deterministic_id();
    let mut profile = Cranelift::default();
    profile.enable_perfmap();
    assert_ne!(regular, Engine::from(profile).deterministic_id());
    let mut source = Cranelift::default();
    source.debug_info_level(DebugInfoLevel::Source);
    assert_ne!(regular, Engine::from(source).deterministic_id());
}

#[test]
fn only_simple_arithmetic_loses_the_frame() {
    let lengths = |config: Cranelift| {
        let engine = Engine::from(config);
        let module = Module::new(
            &engine,
            r#"(module
          (memory 1)
          (func $double (param i32) (result i32) local.get 0 local.get 0 i32.add)
          (func (param i32) (result i32) i32.const 42 local.get 0 i32.div_s)
          (func (param i32) (result i32) local.get 0 i32.load)
          (func (param i32) (result i32) local.get 0 call $double)
          (func (param i32 i32 i32 i32 i32 i32 i32 i32 i32) (result i32) local.get 8)
        )"#,
        )
        .unwrap();
        module
            .sys_artifact()
            .unwrap()
            .finished_function_extents()
            .unwrap()
            .iter()
            .map(|(_, extent)| extent.length)
            .collect::<Vec<_>>()
    };
    let mut debug = Cranelift::new();
    debug.debug_info_level(DebugInfoLevel::Source);
    let original = lengths(debug);
    let optimized = lengths(Cranelift::new());
    eprintln!("function sizes in bytes - source maps {original:?}, default {optimized:?}");
    assert_eq!(optimized.len(), 5);
    assert_eq!(original[1..], optimized[1..]);
    if cfg!(target_arch = "aarch64") {
        assert!(optimized[0] < original[0]);
    } else {
        assert_eq!(optimized[0], original[0]);
    }
}

#[test]
fn tail_calls_traps_and_exception_unwind_remain_usable() {
    let mut features = wasmer_types::Features::default();
    features.tail_call(true).exceptions(true);
    let engine = Engine::new(Box::new(Cranelift::default()), Default::default(), features);
    let mut store = Store::new(engine);
    let module = Module::new(
        &store,
        r#"(module
        (type $task (func (param i32 i32) (result i32)))
        (tag $stop (param i32))
        (table 1 funcref) (elem (i32.const 0) $cycle)
        (func $plus (param i32) (result i32) local.get 0 i32.const 7 i32.add)
        (func $check (param i32) (result i32) i32.const 144 local.get 0 i32.div_s)
        (func $cycle (type $task)
            local.get 0 i32.eqz if
                local.get 1 i32.const 0 i32.lt_s if
                    local.get 1 call $plus throw $stop
                end
                local.get 1 return_call $check
            end
            local.get 0 i32.const 1 i32.sub local.get 1 return_call $through)
        (func $through (type $task)
            local.get 0 local.get 1 i32.const 0 return_call_indirect (type $task))
        (func (export "run") (param i32) (result i32)
            (block $caught (result i32)
                (try_table (result i32) (catch $stop $caught)
                    i32.const 100000 local.get 0 call $cycle))))"#,
    )
    .unwrap();
    let inst = Instance::new(&mut store, &module, &imports! {}).unwrap();
    let run = inst
        .exports
        .get_typed_function::<i32, i32>(&store, "run")
        .unwrap();
    assert_eq!(run.call(&mut store, 9).unwrap(), 16);
    assert_eq!(run.call(&mut store, -3).unwrap(), 4);
    let trap = run.call(&mut store, 0).unwrap_err();
    assert_eq!(trap.trap_code(), Some(TrapCode::IntegerDivisionByZero));
    #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
    assert!(trap.trace().iter().any(|frame| frame.func_index() == 4));
    assert_eq!(run.call(&mut store, 8).unwrap(), 18);
}
