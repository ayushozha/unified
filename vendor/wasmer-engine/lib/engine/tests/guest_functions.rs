//! Function handles belong to a particular guest instance and function index.
#![cfg(all(
    feature = "sys",
    feature = "wat",
    any(feature = "cranelift", feature = "singlepass", feature = "llvm")
))]

use wasmer_engine::{Function, Instance, Module, Store, Table, Value, imports};

const GUEST: &str = r#"(module
    (import "env" "host" (func $host (param i32) (result i32)))
    (table (export "t") 3 funcref)
    (elem (i32.const 0) $private $public $host)
    (global $offset (export "offset") (mut i32) (i32.const 1))
    (func $private (param i32) (result i32) local.get 0 global.get $offset i32.add)
    (func $public (export "other") (param i32) (result i32) local.get 0 i32.const 7 i32.sub)
    (global (export "g") funcref (ref.func $private))
    (func (export "get") (result funcref) ref.func $private))"#;

fn instance(store: &mut Store, module: &Module) -> Instance {
    let host = Function::new_typed(store, |x: i32| x * 2);
    Instance::new(store, module, &imports! {"env" => {"host" => host}}).unwrap()
}

fn function(value: Value) -> Function {
    let Value::FuncRef(Some(f)) = value else {
        panic!("expected function")
    };
    f
}

fn read(table: &Table, store: &mut Store, index: u32) -> Function {
    function(table.get(store, index).unwrap())
}

fn call(f: &Function, store: &mut Store, x: i32) -> i32 {
    f.typed::<i32, i32>(store).unwrap().call(store, x).unwrap()
}

#[test]
fn repeated_private_function_reads_do_not_grow_a_live_instance() {
    let mut store = Store::default();
    let module = Module::new(&store, GUEST).unwrap();
    let guest = instance(&mut store, &module);
    let table = guest.exports.get_table("t").unwrap();
    let initial = store.object_stats().live_functions;
    for i in 0..1024 {
        let f = read(table, &mut store, 0);
        assert_eq!(call(&f, &mut store, i), i + 1);
    }
    store.reclaim();
    let stats = store.object_stats();
    eprintln!(
        "before={initial} after={} slots={}",
        stats.live_functions, stats.capacity_functions
    );
    assert_eq!(stats.live_functions, initial + 1);
    assert_eq!(stats.capacity_functions, initial + 1);
    drop(guest);
    store.reclaim();
    assert_eq!(store.object_stats().total_live_objects(), 0);
}

#[test]
fn table_global_result_and_export_refer_to_the_same_function() {
    let mut store = Store::default();
    let module = Module::new(&store, GUEST).unwrap();
    let guest = instance(&mut store, &module);
    let table = guest.exports.get_table("t").unwrap();
    let private = read(table, &mut store, 0);
    let other = read(table, &mut store, 1);
    assert_ne!(private, other);
    assert_eq!(&other, guest.exports.get_function("other").unwrap());
    let global = guest.exports.get_global("g").unwrap();
    let get = guest.exports.get_function("get").unwrap();
    assert_eq!(private, function(global.get(&mut store)));
    assert_eq!(
        private,
        function(get.call(&mut store, &[]).unwrap()[0].clone())
    );
    let host = read(table, &mut store, 2);
    assert_eq!(call(&host, &mut store, 9), 18);
    table
        .set(&mut store, 0, Value::FuncRef(Some(other.clone())))
        .unwrap();
    assert_eq!(read(table, &mut store, 0), other);
    assert_eq!(call(&other, &mut store, 9), 2);
    drop((guest, other, host));
    store.reclaim();
    assert_eq!(call(&private, &mut store, 9), 10);
    drop(private);
    store.reclaim();
    assert_eq!(store.object_stats().total_live_objects(), 0);
}

#[test]
fn slot_reuse_keeps_each_instances_private_state() {
    let mut store = Store::default();
    let module = Module::new(&store, GUEST).unwrap();
    let first = instance(&mut store, &module);
    let saved = read(first.exports.get_table("t").unwrap(), &mut store, 0);
    drop(first);
    for i in 2..=65 {
        let other = instance(&mut store, &module);
        other
            .exports
            .get_global("offset")
            .unwrap()
            .set(&mut store, Value::I32(i))
            .unwrap();
        let fresh = read(other.exports.get_table("t").unwrap(), &mut store, 0);
        assert_ne!(saved, fresh);
        drop(other);
        store.reclaim();
        assert_eq!(call(&saved, &mut store, 4), 5);
        assert_eq!(call(&fresh, &mut store, 4), 4 + i);
        drop(fresh);
        store.reclaim();
        assert_eq!(store.object_stats().live_instances, 1);
    }
    drop(saved);
    store.reclaim();
    let stats = store.object_stats();
    assert_eq!(stats.total_live_objects(), 0);
    assert_eq!(stats.capacity_instances, 2);
}
