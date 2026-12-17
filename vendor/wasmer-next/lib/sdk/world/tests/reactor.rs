//! Protect boundaries across live checkouts, failure and reuse of one executor.
#![cfg(unix)]
use std::time::{Duration, Instant};
use wasmer_world::{Error, Limits, Program, Reactor};

const MODULE: &str = r#"(module
    (memory (export "memory") 3 4)
    (type $fn (func (result i32)))
    (func $first (result i32) i32.const 1)
    (func $second (result i32) i32.const 2)
    (table (export "functions") 2 2 funcref)
    (elem (i32.const 0) $first $second)
    (global $g (mut i32) (i32.const 0))
    (func (export "_initialize") (global.set $g (i32.const 4)))
    (func (export "boot") (result i32)
        (i32.store8 (i32.const 130000) (i32.const 98)) (i32.const 1))
    (func (export "text_ptr") (result i32) (i32.const 0))
    (func (export "output_ptr") (result i32) (i32.const 65536))
    (func (export "value_ptr") (result i32) (i32.const 131072))
    (func (export "run") (param i32 i32) (result i64)
        (i32.store8 (i32.const 65536) (global.get $g))
        (i32.store8 (i32.const 65537) (i32.load8_u (i32.const 130000)))
        (i32.store8 (i32.const 65538) (call_indirect (type $fn) (i32.const 0)))
        (i32.store8 (i32.const 131072) (local.get 1))
        (global.set $g (i32.load8_u (i32.const 0)))
        (i32.store8 (i32.const 130000) (global.get $g))
        (table.set (i32.const 0) (table.get (i32.const 1)))
        (if (i32.eq (global.get $g) (i32.const 250)) (then unreachable))
        (if (i32.eq (global.get $g) (i32.const 251)) (then (loop (br 0))))
        (if (i32.eq (global.get $g) (i32.const 252)) (then (return (i64.const -1))))
        (if (i32.eq (global.get $g) (i32.const 253)) (then (return (i64.const 65537))))
        (i64.const 12884901889)))"#;

fn limits() -> Limits {
    Limits {
        pages: 4,
        fuel: 50000,
    }
}
fn compile() -> Reactor {
    Reactor::compile(MODULE.as_bytes(), limits()).unwrap()
}
fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(3)
}

#[test]
fn interleaving_preserves_globals_memory_and_function_table() {
    let pool = compile();
    let mut a = pool.checkout();
    let mut b = pool.checkout();
    for (owner, byte) in [(&mut a, 7), (&mut b, 8)] {
        let reply = owner.call(&[byte], 1, deadline()).unwrap();
        assert_eq!(reply.output, [4, 98, 1]);
        assert_eq!(reply.value, [1]);
    }
    for i in 0..64 {
        for (owner, byte) in [(&mut a, 7 + i), (&mut b, 8 + i)] {
            let reply = owner.call(&[byte + 1], 0, deadline()).unwrap();
            assert_eq!(reply.output, [byte, byte, 2]);
            assert_eq!(reply.value, [0]);
        }
    }
    drop(a);
    drop(b);
    for _ in 0..1024 {
        assert_eq!(
            pool.checkout().call(&[1], 0, deadline()).unwrap().output,
            [4, 98, 1]
        );
    }
}

#[test]
fn discard_a_trapped_or_invalid_session_without_losing_its_neighbor() {
    let pool = compile();
    let mut live = pool.checkout();
    live.call(&[34], 1, deadline()).unwrap();
    for byte in [250, 251, 252, 253] {
        let mut broken = pool.checkout();
        let error = broken.call(&[byte], 1, deadline()).unwrap_err();
        if byte == 251 {
            assert!(matches!(error, Error::Exhausted));
        }
        assert!(broken.call(&[9], 1, deadline()).is_err());
        assert_eq!(live.call(&[34], 1, deadline()).unwrap().output, [34, 34, 2]);
        assert_eq!(
            pool.checkout().call(&[8], 1, deadline()).unwrap().output,
            [4, 98, 1]
        );
    }
}

#[test]
fn check_lengths_and_absolute_deadline_before_writing() {
    let pool = compile();
    let mut owner = pool.checkout();
    assert!(owner.call(&vec![1; 65537], 0, deadline()).is_err());
    assert!(owner.call(&[8], 2, deadline()).is_err());
    let reply = owner.call(&vec![2; 65536], 65536, deadline()).unwrap();
    assert_eq!(reply.output, [4, 98, 1]);
    assert!(matches!(
        owner.call(&[1], 1, Instant::now()),
        Err(Error::Timeout)
    ));
}

#[test]
fn interruption_closes_only_the_stalled_session() {
    let pool = Reactor::compile(
        MODULE.as_bytes(),
        Limits {
            pages: 4,
            fuel: 1 << 52,
        },
    )
    .unwrap();
    let mut owner = pool.checkout();
    let end = Instant::now() + Duration::from_millis(10);
    assert!(matches!(owner.call(&[251], 1, end), Err(Error::Timeout)));
    assert!(owner.call(&[8], 1, deadline()).is_err());
    assert_eq!(
        pool.checkout().call(&[8], 1, deadline()).unwrap().output,
        [4, 98, 1]
    );
}

#[test]
fn limited_boot_and_unsupported_modules_never_reach_checkout() {
    assert!(Program::compile(MODULE.as_bytes(), limits()).is_err());
    for bad in [
        MODULE.replace("(export \"functions\")", ""),
        MODULE.replace("2 2 funcref", "2 4 funcref"),
        MODULE.replace("3 4)", "3 5)"),
        MODULE.replace("3 4)", "3)"),
        MODULE.replace("(module", "(module (import \"host\" \"debug\" (func))"),
        MODULE.replace("(module", "(module (func $start) (start $start)"),
        MODULE.replace("(module", "(module (data \"hidden\")"),
        MODULE.replace("(i32.const 131072)", "(i32.const -1)"),
        MODULE.replace("(i32.const 131072)", "(i32.const 65535)"),
        MODULE.replace("(export \"run\")", "(export \"other\")"),
        MODULE.replace(
            "(export \"boot\") (result i32)",
            "(export \"boot\") (result i32) (loop (br 0))",
        ),
    ] {
        assert!(Reactor::compile(bad.as_bytes(), limits()).is_err(), "{bad}");
    }
    assert!(Reactor::compile(MODULE.as_bytes(), Limits { pages: 4, fuel: 0 }).is_err());
}
