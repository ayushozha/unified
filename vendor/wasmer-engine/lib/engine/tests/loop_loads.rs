//! Verify heap effects, trap order and memory aliasing in the public engine.
#![cfg(all(
    feature = "sys",
    feature = "wat",
    feature = "cranelift",
    not(feature = "v8-default")
))]
use wasmer_compiler_cranelift::Cranelift;
use wasmer_engine::{Engine, Instance, Module, Store, imports};

const GUEST: &str = r#"(module
    (memory (export "mem") 1)
    (func $reset (param i32) local.get 0 i32.const 19 i32.store)
    (func (export "fold") (param $p i32) (param $q i32) (param $n i32) (result i32)
        (local $i i32)
        (i32.store (local.get $p) (i32.const 1))
        (block $done (loop $again
            (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
            (i32.store (local.get $p)
                (i32.add (i32.load (local.get $p))
                    (i32.load (i32.add (local.get $q) (i32.mul (local.get $i) (i32.const 4))))))
            (local.set $i (i32.add (local.get $i) (i32.const 1)))
            (br $again)))
        (i32.load (local.get $p)))
    (func (export "effect") (param $p i32) (param $q i32) (param $n i32) (result i32)
        (i32.store (local.get $p) (i32.const 1))
        (block $done (loop $again
            (br_if $done (i32.eqz (local.get $n)))
            (call $reset (local.get $q))
            (i32.store (local.get $p) (i32.add (i32.load (local.get $p)) (i32.const 3)))
            (local.set $n (i32.sub (local.get $n) (i32.const 1)))
            (br $again)))
        (i32.load (local.get $p))))"#;

fn guest(metered: bool) -> (Store, Instance) {
    let mut config = Cranelift::default();
    config.enable_fuel_metering(metered);
    let mut store = Store::new(Engine::from(config));
    let module = Module::new(&store, GUEST).unwrap();
    let instance = Instance::new(&mut store, &module, &imports! {}).unwrap();
    (store, instance)
}

#[test]
fn loops_keep_observable_writes_and_reload_after_calls() {
    let (mut store, g) = guest(false);
    let fold = g
        .exports
        .get_typed_function::<(i32, i32, i32), i32>(&store, "fold")
        .unwrap();
    let effect = g
        .exports
        .get_typed_function::<(i32, i32, i32), i32>(&store, "effect")
        .unwrap();
    let mem = g.exports.get_memory("mem").unwrap();
    let mut seed = 317u32;
    let mut bytes = [0u8; 512];
    for trial in 0..256 {
        for byte in &mut bytes {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            *byte = (seed >> 24) as u8;
        }
        let out = (seed as usize) % 256;
        let input = (seed >> 16) as usize % 128;
        let n = trial % 80;
        mem.view(&store).write(0, &bytes).unwrap();
        let mut value = 1i32;
        bytes[out..out + 4].copy_from_slice(&value.to_le_bytes());
        for i in 0..n {
            let at = input + i * 4;
            value = value.wrapping_add(i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()));
            bytes[out..out + 4].copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(
            fold.call(&mut store, out as i32, input as i32, n as i32)
                .unwrap(),
            value
        );
        let mut actual = [0u8; 512];
        mem.view(&store).read(0, &mut actual).unwrap();
        assert_eq!(actual, bytes);
    }
    assert_eq!(effect.call(&mut store, 4, 4, 2).unwrap(), 22);
    assert_eq!(effect.call(&mut store, 4, 8, 2).unwrap(), 7);
}

#[test]
fn traps_preserve_the_last_completed_iteration_and_reentry() {
    let (mut store, g) = guest(false);
    let f = g
        .exports
        .get_typed_function::<(i32, i32, i32), i32>(&store, "fold")
        .unwrap();
    let m = g.exports.get_memory("mem").unwrap();
    m.view(&store).write(65532, &5i32.to_le_bytes()).unwrap();
    assert!(f.call(&mut store, 0, 65532, 2).is_err());
    let mut output = [0; 4];
    m.view(&store).read(0, &mut output).unwrap();
    assert_eq!(i32::from_le_bytes(output), 6);
    assert_eq!(f.call(&mut store, 0, -1, 0).unwrap(), 1);
    assert!(f.call(&mut store, -1, 0, 0).is_err());
}

#[test]
fn exhaustion_still_interrupts_a_long_running_loop() {
    let (mut store, g) = guest(true);
    let f = g
        .exports
        .get_typed_function::<(i32, i32, i32), i32>(&store, "fold")
        .unwrap();
    store.set_fuel(100);
    assert!(f.call(&mut store, 0, 4, 200).is_err());
    store.set_fuel(1000);
    assert_eq!(f.call(&mut store, 0, 4, 1).unwrap(), 1);
}
