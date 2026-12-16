//! Unit, cross-store, and blast-radius safety tests for `CHK-02`:
//! snapshotting and restoring non-exported internal mutable Wasm globals on unmodified binaries.

#![cfg(all(feature = "sys", feature = "cranelift"))]

use wasmer_compiler_cranelift::Cranelift;
use wasmer_engine::sys::NativeEngineExt;
use wasmer_engine::{Engine, Global, Instance, Module, Store, Type, Value, imports};
use wasmer_types::Features;

fn make_engine() -> Engine {
    let compiler = Cranelift::default();
    let mut features = Features::default();
    features.simd = true;
    features.reference_types = true;
    Engine::new(Box::new(compiler), Default::default(), features)
}

/// Minimal hand-assembled Wasm binary (zero `wat` feature dependency) containing:
/// - 1 imported mutable `i32` global (`"env"."sp"`, index 0)
/// - 1 internal NON-EXPORTED immutable `i32` global (index 1, init = 1000)
/// - 1 internal NON-EXPORTED mutable `i32` global (index 2, init = 10)
/// - 1 internal NON-EXPORTED mutable `i64` global (index 3, init = 100)
/// - 1 internal NON-EXPORTED mutable `f64` global (index 4, init = 1.5)
/// - exported `step(delta: i32) -> i64`: mutates globals 0, 2, 3, 4 and returns `(g0 + g2) as i64 + g3 + (g4 * 10.0) as i64`.
fn build_unexported_globals_wasm() -> Vec<u8> {
    let mut w = Vec::new();
    w.extend_from_slice(b"\0asm\x01\x00\x00\x00");

    // Type section (id=1): 1 func type (i32) -> (i64)
    let ty_sec = [0x01, 0x60, 0x01, 0x7f, 0x01, 0x7e];
    w.push(1);
    w.push(ty_sec.len() as u8);
    w.extend_from_slice(&ty_sec);

    // Import section (id=2): 1 global import "env"."sp" (mut i32)
    let imp_sec = [0x01, 0x03, b'e', b'n', b'v', 0x02, b's', b'p', 0x03, 0x7f, 0x01];
    w.push(2);
    w.push(imp_sec.len() as u8);
    w.extend_from_slice(&imp_sec);

    // Function section (id=3): 1 function of type 0
    w.extend_from_slice(&[3, 2, 1, 0]);

    // Global section (id=6): 4 internal NON-EXPORTED globals (indices 1, 2, 3, 4)
    let mut g_sec = vec![4u8];
    // g1: immutable i32 = 1000 (0xE8 0x07)
    g_sec.extend_from_slice(&[0x7f, 0x00, 0x41, 0xe8, 0x07, 0x0b]);
    // g2: mutable i32 = 10
    g_sec.extend_from_slice(&[0x7f, 0x01, 0x41, 10, 0x0b]);
    // g3: mutable i64 = 100 (0x64 0x00 -> signed LEB 100 is 0xe4 0x00)
    g_sec.extend_from_slice(&[0x7e, 0x01, 0x42, 0xe4, 0x00, 0x0b]);
    // g4: mutable f64 = 1.5
    g_sec.extend_from_slice(&[0x7c, 0x01, 0x44]);
    g_sec.extend_from_slice(&1.5f64.to_le_bytes());
    g_sec.push(0x0b);
    w.push(6);
    w.push(g_sec.len() as u8);
    w.extend_from_slice(&g_sec);

    // Export section (id=7): ONLY export function "step" (func 0) — ZERO globals exported!
    let exp_sec = [0x01, 0x04, b's', b't', b'e', b'p', 0x00, 0x00];
    w.push(7);
    w.push(exp_sec.len() as u8);
    w.extend_from_slice(&exp_sec);

    // Code section (id=10):
    // g0 = g0 - local0
    // g2 = g2 + local0 * 3
    // g3 = g3 + (local0 as i64) * 100
    // g4 = g4 + 0.5
    // return ((g0 + g1 + g2) as i64) + g3 + i64.trunc_f64_s(g4 * 10.0)
    let mut body = vec![0x00]; // 0 locals
    // g0 = g0 - p0
    body.extend_from_slice(&[0x23, 0x00, 0x20, 0x00, 0x6b, 0x24, 0x00]);
    // g2 = g2 + p0 * 3
    body.extend_from_slice(&[0x23, 0x02, 0x20, 0x00, 0x41, 0x03, 0x6c, 0x6a, 0x24, 0x02]);
    // g3 = g3 + i64.extend_i32_s(p0) * 100
    body.extend_from_slice(&[0x23, 0x03, 0x20, 0x00, 0xac, 0x42, 0xe4, 0x00, 0x7e, 0x7c, 0x24, 0x03]);
    // g4 = g4 + 0.5
    body.extend_from_slice(&[0x23, 0x04, 0x44]);
    body.extend_from_slice(&0.5f64.to_le_bytes());
    body.extend_from_slice(&[0xa0, 0x24, 0x04]);
    // return i64.extend_i32_s(g0 + g1 + g2) + g3 + i64.trunc_f64_s(g4 * 10.0)
    body.extend_from_slice(&[
        0x23, 0x00, 0x23, 0x01, 0x6a, 0x23, 0x02, 0x6a, 0xac, // (g0+g1+g2) as i64
        0x23, 0x03, 0x7c, // + g3
        0x23, 0x04, 0x44,
    ]);
    body.extend_from_slice(&10.0f64.to_le_bytes());
    body.extend_from_slice(&[0xa2, 0xb0, 0x7c, 0x0b]); // * 10.0 -> i64.trunc_f64_s + i64.add + end

    let mut code_sec = vec![0x01, body.len() as u8];
    code_sec.extend_from_slice(&body);
    w.push(10);
    w.push(code_sec.len() as u8);
    w.extend_from_slice(&code_sec);
    w
}

/// Minimal Wasm binary with a mutable `funcref` global (must be safely rejected).
fn build_mutable_funcref_global_wasm() -> Vec<u8> {
    let mut w = Vec::new();
    w.extend_from_slice(b"\0asm\x01\x00\x00\x00");
    // Global section (id=6): 1 global of type `(mut funcref)` = `ref.null func`
    let g_sec = [0x01, 0x70, 0x01, 0xd0, 0x70, 0x0b];
    w.push(6);
    w.push(g_sec.len() as u8);
    w.extend_from_slice(&g_sec);
    w
}

#[test]
fn chk02_in_place_rewind_and_cross_store_fork_preserve_unexported_globals() {
    let engine = make_engine();
    let wasm = build_unexported_globals_wasm();

    let mut store_a = Store::new(engine.clone());
    let module = Module::new(&store_a, &wasm).expect("compile unexported-globals module");
    let sp_a1 = Global::new_mut(&mut store_a, Value::I32(4096)).unwrap();
    let sp_a2 = Global::new_mut(&mut store_a, Value::I32(4096)).unwrap();
    let inst_a1 = Instance::new(&mut store_a, &module, &imports! { "env" => { "sp" => sp_a1 } }).unwrap();
    let inst_a2 = Instance::new(&mut store_a, &module, &imports! { "env" => { "sp" => sp_a2 } }).unwrap();

    let step_a1 = inst_a1.exports.get_typed_function::<i32, i64>(&store_a, "step").unwrap();
    let step_a2 = inst_a2.exports.get_typed_function::<i32, i64>(&store_a, "step").unwrap();

    // Advance inst_a1 twice and inst_a2 differently inside the SAME Store!
    let _r1 = step_a1.call(&mut store_a, 5).unwrap();
    let r2 = step_a1.call(&mut store_a, 7).unwrap();
    let sibling_before = step_a2.call(&mut store_a, 19).unwrap();
    assert_ne!(r2, sibling_before);

    // Capture CHK-02 snapshot after step 2 (4 mutable globals: imported g0 + internal g2, g3, g4; immutable g1 skipped!)
    let snap = inst_a1.snapshot_mutable_globals(&store_a).expect("snapshot mutable globals");
    assert_eq!(snap.len(), 4);
    assert_eq!(snap.module_global_count(), 5);
    assert_eq!(snap.entries()[0].1, Type::I32);
    assert_eq!(snap.entries()[2].1, Type::I64);
    assert_eq!(snap.entries()[3].1, Type::F64);

    // Mutate inst_a1 forward (step 3 with delta=11)
    let expected_step3 = step_a1.call(&mut store_a, 11).unwrap();
    let _ = step_a1.call(&mut store_a, 23).unwrap();

    // 1) In-place rewind of inst_a1 must replay step 3 identically AND leave sibling inst_a2 untouched!
    inst_a1.restore_mutable_globals(&mut store_a, &snap).expect("in-place restore");
    let replayed_step3 = step_a1.call(&mut store_a, 11).unwrap();
    assert_eq!(replayed_step3, expected_step3, "in-place rewind must match bit-for-bit");
    let sibling_next = step_a2.call(&mut store_a, 1).unwrap();
    assert!(sibling_next > sibling_before, "sibling instance in same Store must remain isolated");

    // 2) Cross-Store / Cross-Thread fork onto a brand-new Instance & Store!
    let snap_moved = snap.clone();
    let module_moved = module.clone();
    let engine_moved = engine.clone();
    let forked_step3 = std::thread::spawn(move || {
        let mut store_b = Store::new(engine_moved);
        let sp_b = Global::new_mut(&mut store_b, Value::I32(4096)).unwrap();
        let inst_b = Instance::new(&mut store_b, &module_moved, &imports! { "env" => { "sp" => sp_b } }).unwrap();
        inst_b.restore_mutable_globals(&mut store_b, &snap_moved).expect("cross-store restore");
        let step_b = inst_b.exports.get_typed_function::<i32, i64>(&store_b, "step").unwrap();
        step_b.call(&mut store_b, 11).unwrap()
    })
    .join()
    .unwrap();
    assert_eq!(forked_step3, expected_step3, "cross-thread forked Instance must match bit-for-bit");
}

#[test]
fn chk02_rejects_wrong_store_incompatible_module_and_mutable_funcref() {
    let engine = make_engine();
    let wasm = build_unexported_globals_wasm();
    let mut store1 = Store::new(engine.clone());
    let mut store2 = Store::new(engine.clone());
    let module1 = Module::new(&store1, &wasm).unwrap();

    let sp1 = Global::new_mut(&mut store1, Value::I32(1024)).unwrap();
    let inst1 = Instance::new(&mut store1, &module1, &imports! { "env" => { "sp" => sp1 } }).unwrap();

    // Wrong Store check
    assert!(inst1.snapshot_mutable_globals(&store2).is_err());
    let snap1 = inst1.snapshot_mutable_globals(&store1).unwrap();
    assert!(inst1.restore_mutable_globals(&mut store2, &snap1).is_err());

    // Mutable funcref safety check (prevents cross-instance dangling VMFuncRef pointers!)
    let funcref_wasm = build_mutable_funcref_global_wasm();
    let funcref_mod = Module::new(&store1, &funcref_wasm).unwrap();
    let funcref_inst = Instance::new(&mut store1, &funcref_mod, &imports! {}).unwrap();
    let err = funcref_inst.snapshot_mutable_globals(&store1).unwrap_err();
    assert!(err.contains("mutable reference global"), "unexpected error: {err}");

    // Incompatible module count check (must fail atomically without corrupting target!)
    assert!(funcref_inst.restore_mutable_globals(&mut store1, &snap1).is_err());
}
