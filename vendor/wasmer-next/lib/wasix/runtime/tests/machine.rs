//! Machine configuration through the whole stack: the user processes run as and what `uname`
//! reports, seen by hand-written guests.

#![recursion_limit = "256"]

use std::{
    io,
    sync::{Arc, Mutex},
};

use wasix_runtime::{ByteSink, Credentials, EmptySource, LocalFuture, Machine, Stdio, Uname};

#[derive(Default)]
struct Capture(Mutex<Vec<u8>>);

impl ByteSink for Capture {
    fn write<'a>(&'a self, data: &'a [u8]) -> LocalFuture<'a, io::Result<usize>> {
        self.0.lock().unwrap().extend_from_slice(data);
        Box::pin(async move { Ok(data.len()) })
    }
}

async fn run(machine: Machine, wat: &str) -> (i32, Vec<u8>) {
    let wasm = wat::parse_str(wat).expect("valid test module");
    let stdout = Arc::new(Capture::default());
    let stdio = Stdio {
        stdin: Arc::new(EmptySource),
        stdout: stdout.clone(),
        stderr: Arc::new(Capture::default()),
    };
    let status = machine.run(&wasm, stdio).await.unwrap();
    let stdout = stdout.0.lock().unwrap().clone();
    (status, stdout)
}

/// A task from `thread-spawn` starts with `__stack_pointer` at the top of its stack and
/// `__tls_base` at `tls` with `CLONE_SETTLS`, else at its creator's: its entry exits with 42
/// when both are right.
#[tokio::test]
async fn thread_spawn_sets_the_stack_pointer_and_tls_base_of_the_new_task() {
    // (extra flags, the TLS base the thread must start with)
    let cases = [(0, 0x1230), (0x80000 /* CLONE_SETTLS */, 0x5670)];
    for (settls, tls) in cases {
        let wat = format!(
            r#"
  (module
    (import "env" "memory" (memory 1 1 shared))
    (import "wasixv2" "thread_spawn" (func $spawn (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "futex_time64" (func $futex (param i32 i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (global $sp (export "__stack_pointer") (mut i32) (i32.const 0xe000))
    (global $tls (export "__tls_base") (mut i32) (i32.const 0))
    (export "memory" (memory 0))
    (func (export "wasixv2_thread_start") (param i32 i32)
      (call $exit (i32.add (i32.const 40)
        (i32.add (i32.eq (global.get $sp) (i32.const 0xf000))
                 (i32.shl (i32.eq (global.get $tls) (i32.const {tls})) (i32.const 1)))))
      unreachable)
    (func (export "_start")
      (global.set $tls (i32.const 0x1230))
      (i64.store (i32.const 0xf000) (i64.const {flags}))
      (i64.store (i32.const 0xf028) (i64.const 0xe000))
      (i64.store (i32.const 0xf030) (i64.const 0x1000))
      (i64.store (i32.const 0xf038) (i64.const 0x5670))
      (if (i32.lt_s (call $spawn (i32.const 0xf000) (i32.const 88) (i32.const 0xf100) (i32.const 8))
                    (i32.const 0))
        (then (call $exit (i32.const 1))))
      ;; FUTEX_WAIT_PRIVATE without a timeout: the thread's exit_group ends the wait.
      (drop (call $futex (i32.const 0x400) (i32.const 128) (i32.const 0) (i32.const 0)
                         (i32.const 0) (i32.const 0)))
      (call $exit (i32.const 2))
      unreachable))
"#,
            flags = 0x10f00 | settls,
        );
        let (status, _) = run(Machine::new(), &wat).await;
        assert_eq!(status, 43, "CLONE_SETTLS {settls:#x}");
    }
}

/// `signal-callback-register` refuses a callback that is not `(i32, i32, i32) -> ()` and any
/// flag; inside the handler it installs, `context-switch` and `context-destroy` are
/// `EOPNOTSUPP` even for the current context, and a switch to the current context works again
/// once the handler has returned. Each failed check sets a bit of the exit status.
#[tokio::test]
async fn signal_handlers_cannot_switch_contexts_and_callbacks_are_checked_at_registration() {
    let wat = r#"
  (module
    (import "wasixv2" "signal_callback_register" (func $register (param i32 i32) (result i32)))
    (import "wasixv2" "rt_sigaction" (func $sigaction (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "getpid" (func $getpid (result i32)))
    (import "wasixv2" "kill" (func $kill (param i32 i32) (result i32)))
    (import "wasixv2" "context_switch" (func $switch (param i64) (result i32)))
    (import "wasixv2" "context_destroy" (func $destroy (param i64) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    (global (export "__stack_pointer") (mut i32) (i32.const 0x8000))
    (table (export "__indirect_function_table") 3 funcref)
    (elem (i32.const 1) $trampoline $wrong)
    (func $trampoline (param i32 i32 i32)
      (i32.store (i32.const 0x100) (call $switch (i64.const 0)))
      (i32.store (i32.const 0x104) (call $destroy (i64.const 0))))
    ;; Not a trampoline, but a handler the trampoline could call.
    (func $wrong (param i32))
    (func $check (param $failed i32) (param $bit i32) (param $status i32) (result i32)
      (select (i32.or (local.get $status) (local.get $bit)) (local.get $status)
              (local.get $failed)))
    (func (export "_start") (local $status i32)
      (local.set $status (call $check
        (i32.ne (call $register (i32.const 2) (i32.const 0)) (i32.const -22))
        (i32.const 1) (local.get $status)))
      (local.set $status (call $check
        (i32.ne (call $register (i32.const 1) (i32.const 1)) (i32.const -22))
        (i32.const 2) (local.get $status)))
      (local.set $status (call $check
        (i32.ne (call $register (i32.const 1) (i32.const 0)) (i32.const 0))
        (i32.const 4) (local.get $status)))
      ;; SIGUSR1 to the handler at table index 2: the trampoline runs as `kill` returns.
      (i32.store (i32.const 0x200) (i32.const 2))
      (drop (call $sigaction (i32.const 10) (i32.const 0x200) (i32.const 0) (i32.const 8)))
      (drop (call $kill (call $getpid) (i32.const 10)))
      (local.set $status (call $check
        (i32.ne (i32.load (i32.const 0x100)) (i32.const -95))
        (i32.const 8) (local.get $status)))
      (local.set $status (call $check
        (i32.ne (i32.load (i32.const 0x104)) (i32.const -95))
        (i32.const 16) (local.get $status)))
      (local.set $status (call $check
        (i32.ne (call $switch (i64.const 0)) (i32.const 0))
        (i32.const 32) (local.get $status)))
      (call $exit (local.get $status))
      unreachable))
"#;
    let (status, _) = run(Machine::new(), wat).await;
    assert_eq!(status, 0, "failed checks {status:#b}");
}

/// `call-dynamic`: strict (flags 0) checks both buffer sizes before the callee runs; the retired
/// bit 0x1 and unknown bits are `EINVAL` even before the target is looked up; `LAX` reads and
/// writes whole-value prefixes and zeroes the rest. Each guest exits with the number of its
/// first failed check.
#[tokio::test]
async fn call_dynamic_is_strict_by_default_and_lax_uses_whole_value_prefixes() {
    let call = r#"
  (module
    (import "wasixv2" "call_dynamic" (func $call (param i32 i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    (global (export "__stack_pointer") (mut i32) (i32.const 0x8000))
    (table (export "__indirect_function_table") 2 funcref)
    (elem (i32.const 1) $swap)
    (global $calls (mut i32) (i32.const 0))
    ;; Counts its calls and returns its arguments swapped.
    (func $swap (param i64 i32) (result i32 i64)
      (global.set $calls (i32.add (global.get $calls) (i32.const 1)))
      (local.get 1) (local.get 0))
    (func $expect (param $got i32) (param $want i32) (param $check i32)
      (if (i32.ne (local.get $got) (local.get $want)) (then (call $exit (local.get $check)))))
    ;; Calls $swap with the arguments (5, 9) at 0x100; results go to 0x200, filled with 0x7a.
    (func $invoke (param $values_len i32) (param $results_len i32) (param $flags i32) (result i32)
      (i64.store (i32.const 0x100) (i64.const 5))
      (i32.store (i32.const 0x108) (i32.const 9))
      (memory.fill (i32.const 0x200) (i32.const 0x7a) (i32.const 16))
      (call $call (i32.const 1) (i32.const 0x100) (local.get $values_len)
                  (i32.const 0x200) (local.get $results_len) (local.get $flags)))
    (func $result_i32 (param $at i32) (result i32) (i32.load (local.get $at)))
    (func $result_i64 (param $at i32) (result i32) (i32.wrap_i64 (i64.load (local.get $at))))
    (func (export "_start")
      ;; Strict with the exact sizes calls; any other size fails before the callee runs.
      (call $expect (call $invoke (i32.const 12) (i32.const 12) (i32.const 0)) (i32.const 0) (i32.const 1))
      (call $expect (call $result_i32 (i32.const 0x200)) (i32.const 9) (i32.const 2))
      (call $expect (call $result_i64 (i32.const 0x204)) (i32.const 5) (i32.const 3))
      (call $expect (call $invoke (i32.const 8) (i32.const 12) (i32.const 0)) (i32.const -22) (i32.const 4))
      (call $expect (call $invoke (i32.const 12) (i32.const 8) (i32.const 0)) (i32.const -22) (i32.const 5))
      (call $expect (call $invoke (i32.const 12) (i32.const 16) (i32.const 0)) (i32.const -22) (i32.const 6))
      ;; The retired 0x1 and unknown bits, alone or with LAX.
      (call $expect (call $invoke (i32.const 12) (i32.const 12) (i32.const 1)) (i32.const -22) (i32.const 7))
      (call $expect (call $invoke (i32.const 12) (i32.const 12) (i32.const 3)) (i32.const -22) (i32.const 8))
      (call $expect (call $invoke (i32.const 12) (i32.const 12) (i32.const 0x80000002)) (i32.const -22) (i32.const 9))
      (call $expect (global.get $calls) (i32.const 1) (i32.const 10))
      ;; LAX with 4 input bytes: the i64 is incomplete, so both arguments are zero, not (0, 5).
      (call $expect (call $invoke (i32.const 4) (i32.const 12) (i32.const 2)) (i32.const 0) (i32.const 11))
      (call $expect (call $result_i32 (i32.const 0x200)) (i32.const 0) (i32.const 12))
      (call $expect (call $result_i64 (i32.const 0x204)) (i32.const 0) (i32.const 13))
      ;; LAX with an output ending inside the i64: the i32 is written and the rest zeroed.
      (call $expect (call $invoke (i32.const 12) (i32.const 8) (i32.const 2)) (i32.const 0) (i32.const 14))
      (call $expect (call $result_i32 (i32.const 0x200)) (i32.const 9) (i32.const 15))
      (call $expect (call $result_i32 (i32.const 0x204)) (i32.const 0) (i32.const 16))
      (call $expect (call $result_i32 (i32.const 0x208)) (i32.const 0x7a7a7a7a) (i32.const 17))
      ;; LAX ignores excess input and zeroes excess output.
      (call $expect (call $invoke (i32.const 16) (i32.const 16) (i32.const 2)) (i32.const 0) (i32.const 18))
      (call $expect (call $result_i32 (i32.const 0x200)) (i32.const 9) (i32.const 19))
      (call $expect (call $result_i64 (i32.const 0x204)) (i32.const 5) (i32.const 20))
      (call $expect (call $result_i32 (i32.const 0x20c)) (i32.const 0) (i32.const 21))
      ;; LAX with zero-length buffers never uses their pointers.
      (call $expect (call $call (i32.const 1) (i32.const -1) (i32.const 0) (i32.const -1) (i32.const 0)
                               (i32.const 2)) (i32.const 0) (i32.const 22))
      (call $expect (global.get $calls) (i32.const 5) (i32.const 23))
      (call $exit (i32.const 0))
      unreachable))
"#;
    // Without a function table the lookup would be EOPNOTSUPP: the flags are checked first.
    let flags_first = r#"
  (module
    (import "wasixv2" "call_dynamic" (func $call (param i32 i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    (global (export "__stack_pointer") (mut i32) (i32.const 0x8000))
    (func (export "_start")
      (if (i32.ne (call $call (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)
                              (i32.const 1)) (i32.const -22))
        (then (call $exit (i32.const 1))))
      (if (i32.ne (call $call (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)
                              (i32.const 2)) (i32.const -95))
        (then (call $exit (i32.const 2))))
      (call $exit (i32.const 0))
      unreachable))
"#;
    for (name, wat) in [("call", call), ("flags first", flags_first)] {
        let (status, _) = run(Machine::new(), wat).await;
        assert_eq!(status, 0, "{name}: failed check {status}");
    }
}

/// `reflect-signature`: a record below 12 bytes and an invalid target are `EINVAL` and write
/// nothing; a longer record's tail is zeroed; a record reaching past memory is `EFAULT` before
/// any write, however large; a type buffer too small is `EOVERFLOW` with the counts written and
/// neither array. The guest exits with the number of its first failed check.
#[tokio::test]
async fn reflect_signature_writes_a_sized_record_and_probes_counts() {
    let wat = r#"
  (module
    (import "wasixv2" "reflect_signature"
      (func $reflect (param i32 i32 i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    ;; Reflection and ordinary process execution do not require a shadow stack.
    ;; Slot 2 is empty.
    (table (export "__indirect_function_table") 3 funcref)
    (elem (i32.const 1) $target)
    (func $target (param i64 f32) (result f64 i32) (f64.const 0) (i32.const 0))
    (func $expect (param $got i32) (param $want i32) (param $check i32)
      (if (i32.ne (local.get $got) (local.get $want)) (then (call $exit (local.get $check)))))
    (func $untouched (param $at i32) (param $check i32)
      (call $expect (i32.load (local.get $at)) (i32.const 0x7a7a7a7a) (local.get $check)))
    ;; Reflects `function` with type buffers at 0x100 and 0x110 and the record at `record`,
    ;; after filling 0x100..0x120 and 0x200..0x220 with 0x7a.
    (func $probe (param $function i32) (param $arguments_len i32) (param $results_len i32)
                 (param $record i32) (param $size i32) (result i32)
      (memory.fill (i32.const 0x100) (i32.const 0x7a) (i32.const 0x20))
      (memory.fill (i32.const 0x200) (i32.const 0x7a) (i32.const 0x20))
      (call $reflect (local.get $function) (i32.const 0x100) (local.get $arguments_len)
                     (i32.const 0x110) (local.get $results_len) (local.get $record) (local.get $size)))
    (func (export "_start")
      ;; A record below 12 bytes.
      (call $expect (call $probe (i32.const 1) (i32.const 2) (i32.const 2) (i32.const 0x200) (i32.const 11))
                    (i32.const -22) (i32.const 1))
      (call $untouched (i32.const 0x200) (i32.const 2))
      (call $untouched (i32.const 0x100) (i32.const 3))
      ;; The 12-byte record and both type arrays: i64 = 1, f32 = 2; f64 = 3, i32 = 0.
      (call $expect (call $probe (i32.const 1) (i32.const 2) (i32.const 2) (i32.const 0x200) (i32.const 12))
                    (i32.const 0) (i32.const 4))
      (call $expect (i32.load (i32.const 0x200)) (i32.const 1) (i32.const 31))
      (call $expect (i32.load (i32.const 0x204)) (i32.const 2) (i32.const 5))
      (call $expect (i32.load (i32.const 0x208)) (i32.const 2) (i32.const 6))
      (call $untouched (i32.const 0x20c) (i32.const 7))
      (call $expect (i32.load16_u (i32.const 0x100)) (i32.const 0x0201) (i32.const 8))
      (call $expect (i32.load16_u (i32.const 0x110)) (i32.const 0x0003) (i32.const 9))
      (call $untouched (i32.const 0x112) (i32.const 10))
      ;; A 20-byte record: the 8 bytes after the known fields are zero, nothing after it written.
      (call $expect (call $probe (i32.const 1) (i32.const 2) (i32.const 2) (i32.const 0x200) (i32.const 20))
                    (i32.const 0) (i32.const 11))
      (call $expect (i32.wrap_i64 (i64.load (i32.const 0x20c))) (i32.const 0) (i32.const 12))
      (call $expect (i32.wrap_i64 (i64.shr_u (i64.load (i32.const 0x20c)) (i64.const 32)))
                    (i32.const 0) (i32.const 13))
      (call $untouched (i32.const 0x214) (i32.const 14))
      ;; Records reaching past memory, by 4 GiB or by 4 bytes.
      (call $expect (call $probe (i32.const 1) (i32.const 2) (i32.const 2) (i32.const 0x200) (i32.const -1))
                    (i32.const -14) (i32.const 15))
      (call $untouched (i32.const 0x200) (i32.const 16))
      (call $expect (call $probe (i32.const 1) (i32.const 2) (i32.const 2) (i32.const 0xfff8) (i32.const 12))
                    (i32.const -14) (i32.const 17))
      ;; Null type buffers of zero length probe the counts.
      (memory.fill (i32.const 0x200) (i32.const 0x7a) (i32.const 0x20))
      (call $expect (call $reflect (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)
                                   (i32.const 0x200) (i32.const 12)) (i32.const -75) (i32.const 18))
      (call $expect (i32.load (i32.const 0x204)) (i32.const 2) (i32.const 19))
      (call $expect (i32.load (i32.const 0x208)) (i32.const 2) (i32.const 20))
      ;; One type buffer too small: the counts are written but neither array.
      (call $expect (call $probe (i32.const 1) (i32.const 1) (i32.const 2) (i32.const 0x200) (i32.const 12))
                    (i32.const -75) (i32.const 21))
      (call $expect (i32.load (i32.const 0x204)) (i32.const 2) (i32.const 22))
      (call $untouched (i32.const 0x100) (i32.const 23))
      (call $untouched (i32.const 0x110) (i32.const 24))
      ;; An empty slot and a slot beyond the table.
      (call $expect (call $probe (i32.const 2) (i32.const 2) (i32.const 2) (i32.const 0x200) (i32.const 12))
                    (i32.const -22) (i32.const 25))
      (call $untouched (i32.const 0x200) (i32.const 26))
      (call $untouched (i32.const 0x204) (i32.const 27))
      (call $expect (call $probe (i32.const 999) (i32.const 2) (i32.const 2) (i32.const 0x200) (i32.const 12))
                    (i32.const -22) (i32.const 28))
      (call $untouched (i32.const 0x200) (i32.const 29))
      (call $untouched (i32.const 0x100) (i32.const 30))
      (call $exit (i32.const 0))
      unreachable))
"#;
    let (status, _) = run(Machine::new(), wat).await;
    assert_eq!(status, 0, "failed check {status}");
}

/// Shadow-stack-dependent features fail at use, while a mutable table remains reflectable.
#[tokio::test]
async fn missing_shadow_stack_does_not_prevent_execution_or_reflection() {
    let wat = r#"(module
      (import "env" "memory" (memory 1 1 shared))
      (import "wasixv2" "signal_callback_register" (func $register (param i32 i32) (result i32)))
      (import "wasixv2" "thread_spawn" (func $spawn (param i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "reflect_signature" (func $reflect (param i32 i32 i32 i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit (param i32)))
      (export "memory" (memory 0))
      (global (export "__tls_base") (mut i32) (i32.const 0))
      (table (export "__indirect_function_table") 3 funcref)
      (elem (i32.const 1) $empty $handler)
      (func $empty)
      (func $handler (param i32 i32 i32))
      (func (export "wasixv2_thread_start") (param i32 i32) unreachable)
      (func $check (param $got i32) (param $want i32) (param $id i32)
        (if (i32.ne (local.get $got) (local.get $want)) (then (call $exit (local.get $id)))))
      (func $probe (result i32)
        (call $reflect (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)
          (i32.const 512) (i32.const 12)))
      (func (export "_start")
        (call $check (call $register (i32.const 2) (i32.const 0)) (i32.const -95) (i32.const 1))
        ;; Missing stack is detected before dereferencing even these invalid argument pointers.
        (call $check (call $spawn (i32.const -1) (i32.const 88) (i32.const -1) (i32.const 8))
          (i32.const -95) (i32.const 2))
        (call $check (call $probe) (i32.const 0) (i32.const 3))
        (call $check (i32.load (i32.const 512)) (i32.const 0) (i32.const 4))
        (i32.const 1) (ref.func $handler) (table.set 0)
        (call $check (call $probe) (i32.const -75) (i32.const 5))
        (call $check (i32.load (i32.const 516)) (i32.const 3) (i32.const 6))
        (call $check (i32.load (i32.const 512)) (i32.const 0) (i32.const 7))
        (call $exit (i32.const 0))))"#;
    let (status, _) = run(Machine::new(), wat).await;
    assert_eq!(status, 0, "failed check {status}");
}

/// Compiled-only embedding has no source proof, even for an apparently immutable table.
#[tokio::test]
async fn compiled_module_reflection_requires_source_analysis() {
    let wasm = wat::parse_str(r#"(module
      (import "wasixv2" "reflect_signature" (func $reflect (param i32 i32 i32 i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit (param i32)))
      (memory (export "memory") 1)
      (table (export "__indirect_function_table") 2 funcref)
      (elem (i32.const 1) $target)
      (func $target)
      (func (export "_start")
        (drop (call $reflect (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 512) (i32.const 12)))
        (call $exit (i32.load (i32.const 512)))))"#).unwrap();
    let engine = wasix_runtime::Engine::default();
    let module = wasmer::Module::new(&engine, &wasm).unwrap();
    for known_source in [false, true] {
        let mut machine = Machine::new();
        if known_source {
            machine.set_module_analysis(&module, wasix_runtime::TableAnalysis::scan(&wasm));
        }
        let status = machine
            .run_module(
                &engine,
                &module,
                wasix_runtime::ProcessConfig {
                    args: Vec::new(),
                    env: Vec::new(),
                    stdio: Stdio {
                        stdin: Arc::new(EmptySource),
                        stdout: Arc::new(Capture::default()),
                        stderr: Arc::new(Capture::default()),
                    },
                },
            )
            .await
            .unwrap();
        assert_eq!(status, i32::from(known_source));
    }
}

/// Prints `uname -n` and `uname -r`, space-separated, and exits with its effective uid.
const UNAME_WAT: &str = r#"
  (module
    (import "wasixv2" "uname" (func $uname (param i32) (result i32)))
    (import "wasixv2" "geteuid" (func $geteuid (result i32)))
    (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit_group (param i32)))
    (memory (export "memory") 1)
    (data (i32.const 8) " ")

    (func $strlen (param $p i32) (result i32) (local $n i32)
      (block $done
        (loop $next
          (br_if $done (i32.eqz (i32.load8_u (i32.add (local.get $p) (local.get $n)))))
          (local.set $n (i32.add (local.get $n) (i32.const 1)))
          (br $next)))
      (local.get $n))

    (func $print (param $p i32)
      (drop (call $write (i32.const 1) (local.get $p) (call $strlen (local.get $p)))))

    (func (export "_start")
      (drop (call $uname (i32.const 1024)))
      ;; nodename is the second 65-byte field, release the third.
      (call $print (i32.const 1089))
      (drop (call $write (i32.const 1) (i32.const 8) (i32.const 1)))
      (call $print (i32.const 1154))
      (call $exit_group (call $geteuid))
      unreachable))
"#;

#[tokio::test]
async fn uname_and_user_come_from_the_machine_configuration() {
    let uname = Uname::default()
        .with_nodename("box")
        .and_then(|uname| uname.with_release("6.1.0"))
        .unwrap();
    let machine = Machine::builder()
        .user(Credentials::new(42, 42))
        .uname(uname)
        .build();

    assert_eq!(run(machine, UNAME_WAT).await, (42, b"box 6.1.0".to_vec()));
    assert_eq!(
        run(Machine::new(), UNAME_WAT).await,
        (1, b"localhost 7.2.0-wasixv2".to_vec())
    );
}

/// Binds TCP port 80, then creates `/f`, gives it to uid 1234 and makes it mode 0, and opens
/// it for reading. Exits with 0, or with the step that failed after printing its errno as one
/// byte.
const ROOT_ONLY_WAT: &str = r#"
  (module
    (import "wasixv2" "socket" (func $socket (param i32 i32 i32) (result i32)))
    (import "wasixv2" "bind" (func $bind (param i32 i32 i32) (result i32)))
    (import "wasixv2" "openat" (func $openat (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "fchownat" (func $fchownat (param i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "fchmodat" (func $fchmodat (param i32 i32 i32) (result i32)))
    (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit_group (param i32)))
    (memory (export "memory") 1)
    ;; sockaddr_in for 127.0.0.1:80
    (data (i32.const 16) "\02\00\00\50\7f\00\00\01\00\00\00\00\00\00\00\00")
    (data (i32.const 32) "/f\00")

    (func $check (param $v i32) (param $step i32) (result i32)
      (if (i32.lt_s (local.get $v) (i32.const 0))
        (then
          (i32.store8 (i32.const 0) (i32.sub (i32.const 0) (local.get $v)))
          (drop (call $write (i32.const 1) (i32.const 0) (i32.const 1)))
          (call $exit_group (local.get $step))
          unreachable))
      (local.get $v))

    (func (export "_start") (local $fd i32)
      (local.set $fd (call $check (call $socket (i32.const 2) (i32.const 1) (i32.const 0)) (i32.const 1)))
      (drop (call $check (call $bind (local.get $fd) (i32.const 16) (i32.const 16)) (i32.const 2)))
      ;; O_WRONLY | O_CREAT, 0600
      (drop (call $check (call $openat (i32.const -100) (i32.const 32) (i32.const 0x41) (i32.const 384)) (i32.const 3)))
      (drop (call $check (call $fchownat (i32.const -100) (i32.const 32) (i32.const 1234) (i32.const 1234) (i32.const 0)) (i32.const 4)))
      (drop (call $check (call $fchmodat (i32.const -100) (i32.const 32) (i32.const 0)) (i32.const 5)))
      (drop (call $check (call $openat (i32.const -100) (i32.const 32) (i32.const 0) (i32.const 0)) (i32.const 6)))
      (call $exit_group (i32.const 0))
      unreachable))
"#;

const EACCES: u8 = 13;

#[tokio::test]
async fn root_binds_low_ports_and_overrides_file_permissions() {
    let root = Machine::builder().user(Credentials::new(0, 0)).build();
    assert_eq!(run(root, ROOT_ONLY_WAT).await, (0, Vec::new()));

    // The unprivileged default user fails at the bind.
    assert_eq!(run(Machine::new(), ROOT_ONLY_WAT).await, (2, vec![EACCES]));
}

/// The default environment names the user's home directory from `/etc/passwd` and musl's
/// search path, which holds `/bin` and `/usr/bin`, where commands are installed.
#[tokio::test]
async fn the_default_environment_has_the_users_home_and_a_path() {
    let path = "PATH=/usr/local/bin:/bin:/usr/bin";
    assert_eq!(Machine::new().default_env(), ["HOME=/home/user", path]);
    let root = Machine::builder().user(Credentials::new(0, 0)).build();
    assert_eq!(root.default_env(), ["HOME=/root", path]);
}

/// Prints `/etc/passwd`, then `/etc/group`; exits with 1 if it cannot open one.
const ACCOUNTS_WAT: &str = r#"
  (module
    (import "wasixv2" "openat" (func $openat (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
    (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit_group (param i32)))
    (memory (export "memory") 1)
    (data (i32.const 16) "/etc/passwd\00")
    (data (i32.const 32) "/etc/group\00")

    (func $cat (param $path i32) (local $fd i32) (local $n i32)
      (local.set $fd (call $openat (i32.const -100) (local.get $path) (i32.const 0) (i32.const 0)))
      (if (i32.lt_s (local.get $fd) (i32.const 0))
        (then (call $exit_group (i32.const 1)) unreachable))
      (loop $more
        (local.set $n (call $read (local.get $fd) (i32.const 1024) (i32.const 4096)))
        (if (i32.gt_s (local.get $n) (i32.const 0))
          (then
            (drop (call $write (i32.const 1) (i32.const 1024) (local.get $n)))
            (br $more)))))

    (func (export "_start")
      (call $cat (i32.const 16))
      (call $cat (i32.const 32))
      (call $exit_group (i32.const 0))
      unreachable))
"#;

/// The default root has Debian's names for root and the unprivileged `nobody` (LTP's root-only
/// tests switch to it) and for the `users` group, besides the user's own entries; a user that
/// is one of those accounts gets no second entry.
#[tokio::test]
async fn the_default_root_names_root_nobody_and_the_user() {
    let system_users = "root:x:0:0:root:/root:/bin/sh\n\
                        nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n";
    let system_groups = "root:x:0:\nusers:x:100:\nnogroup:x:65534:\n";

    let (status, out) = run(Machine::new(), ACCOUNTS_WAT).await;
    let expected =
        format!("{system_users}user:x:1:1:user:/home/user:/bin/sh\n{system_groups}user:x:1:\n");
    assert_eq!((status, String::from_utf8(out).unwrap()), (0, expected));

    let root = Machine::builder().user(Credentials::new(0, 0)).build();
    let (status, out) = run(root, ACCOUNTS_WAT).await;
    let expected = format!("{system_users}{system_groups}");
    assert_eq!((status, String::from_utf8(out).unwrap()), (0, expected));

    let nobody = Machine::builder()
        .user(Credentials::new(65534, 100))
        .build();
    assert_eq!(nobody.default_env()[0], "HOME=/nonexistent");
    let (status, out) = run(nobody, ACCOUNTS_WAT).await;
    let expected = format!("{system_users}{system_groups}");
    assert_eq!((status, String::from_utf8(out).unwrap()), (0, expected));
}

/// Prints the target of `/var/run`, a newline, then `/lib/modules/6.1.0/modules.builtin`;
/// exits with the errno of a call that fails.
const KERNEL_FILES_WAT: &str = r#"
  (module
    (import "wasixv2" "readlinkat" (func $readlinkat (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "openat" (func $openat (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
    (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit_group (param i32)))
    (memory (export "memory") 1)
    (data (i32.const 16) "/var/run\00")
    (data (i32.const 32) "/lib/modules/6.1.0/modules.builtin\00")
    (data (i32.const 96) "\n")

    (func $check (param $v i32) (result i32)
      (if (i32.lt_s (local.get $v) (i32.const 0))
        (then (call $exit_group (i32.sub (i32.const 0) (local.get $v))) unreachable))
      (local.get $v))

    (func (export "_start") (local $fd i32) (local $n i32)
      (local.set $n (call $check (call $readlinkat (i32.const -100) (i32.const 16) (i32.const 1024) (i32.const 64))))
      (drop (call $write (i32.const 1) (i32.const 1024) (local.get $n)))
      (drop (call $write (i32.const 1) (i32.const 96) (i32.const 1)))
      (local.set $fd (call $check (call $openat (i32.const -100) (i32.const 32) (i32.const 0) (i32.const 0))))
      (loop $more
        (local.set $n (call $check (call $read (local.get $fd) (i32.const 1024) (i32.const 4096))))
        (if (i32.gt_s (local.get $n) (i32.const 0))
          (then
            (drop (call $write (i32.const 1) (i32.const 1024) (local.get $n)))
            (br $more))))
      (call $exit_group (i32.const 0))
      unreachable))
"#;

/// The default root links `/var/run` to `/run` and describes the kernel in
/// `/lib/modules/<release>`, for the release `uname` reports: the drivers it has built in.
#[tokio::test]
async fn the_default_root_has_run_and_the_kernels_modules_list() {
    let machine = Machine::builder()
        .uname(Uname::default().with_release("6.1.0").unwrap())
        .build();
    let (status, out) = run(machine, KERNEL_FILES_WAT).await;
    let out = String::from_utf8(out).unwrap();
    assert_eq!(status, 0, "{out}");
    let (link, builtin) = out.split_once('\n').unwrap();
    assert_eq!(link, "/run");
    assert!(builtin.lines().any(|l| l == "kernel/drivers/net/veth.ko"));
    assert!(builtin.lines().any(|l| l == "kernel/drivers/net/dummy.ko"));
}

/// The default root lists the IP protocols in `/etc/protocols`, as a Linux system's `netbase`
/// does, including the IPv6 extension headers RFC 3542 names.
#[tokio::test]
async fn the_default_root_lists_the_ip_protocols() {
    let wat = ACCOUNTS_WAT
        .replace(r#""/etc/passwd\00""#, r#""/etc/protocols\00""#)
        .replace("(call $cat (i32.const 32))\n", "");
    let (status, out) = run(Machine::new(), &wat).await;
    assert_eq!(status, 0);
    let out = String::from_utf8(out).unwrap();
    let number = |name: &str| {
        out.lines()
            .filter(|line| !line.starts_with('#'))
            .find_map(|line| {
                let mut fields = line.split_whitespace();
                (fields.next() == Some(name))
                    .then(|| fields.next().unwrap().parse::<u32>().unwrap())
            })
    };
    for (name, proto) in [
        ("ip", 0),
        ("hopopt", 0),
        ("tcp", 6),
        ("udp", 17),
        ("ipv6-icmp", 58),
    ] {
        assert_eq!(number(name), Some(proto), "{name}");
    }
}

/// Prints `ready`, then waits in `ppoll` with nothing to poll and no timeout, forever.
const BLOCK_WAT: &str = r#"
  (module
    (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
    (import "wasixv2" "ppoll_time64" (func $ppoll (param i32 i32 i32 i32 i32) (result i32)))
    (memory (export "memory") 1)
    (data (i32.const 16) "ready\n")
    (func (export "_start")
      (drop (call $write (i32.const 1) (i32.const 16) (i32.const 6)))
      (loop $forever
        (drop (call $ppoll (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 8)))
        (br $forever))))
"#;

/// Waits until `stdout` holds `ready\n`.
/// Prints `/proc/1/comm` (nothing when it is missing) and exits with
/// `getppid() * 16 + getpid()`.
const INIT_WAT: &str = r#"
  (module
    (import "wasixv2" "openat" (func $openat (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
    (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
    (import "wasixv2" "getpid" (func $getpid (result i32)))
    (import "wasixv2" "getppid" (func $getppid (result i32)))
    (import "wasixv2" "exit_group" (func $exit_group (param i32)))
    (memory (export "memory") 1)
    (data (i32.const 16) "/proc/1/comm\00")

    (func (export "_start") (local $fd i32) (local $n i32)
      (local.set $fd (call $openat (i32.const -100) (i32.const 16) (i32.const 0) (i32.const 0)))
      (if (i32.ge_s (local.get $fd) (i32.const 0))
        (then
          (local.set $n (call $read (local.get $fd) (i32.const 64) (i32.const 64)))
          (drop (call $write (i32.const 1) (i32.const 64) (local.get $n)))))
      (call $exit_group
        (i32.add (i32.mul (call $getppid) (i32.const 16)) (call $getpid)))
      unreachable))
"#;

/// By default the machine boots with an init as pid 1, whose child the program is; without
/// one the program is pid 1 with no parent.
#[tokio::test]
async fn programs_run_as_children_of_init_unless_the_machine_has_none() {
    assert_eq!(
        run(Machine::new(), INIT_WAT).await,
        (16 + 2, b"init\n".to_vec())
    );
    let without = Machine::builder().init(false).build();
    let (status, _) = run(without, INIT_WAT).await;
    assert_eq!(status, 1);
}

async fn ready(stdout: &Capture) {
    while stdout.0.lock().unwrap().as_slice() != b"ready\n" {
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

fn stdio(stdout: &Arc<Capture>) -> Stdio {
    Stdio {
        stdin: Arc::new(EmptySource),
        stdout: stdout.clone(),
        stderr: Arc::new(Capture::default()),
    }
}

/// `shutdown` kills every process and returns once they are gone; their runs end with
/// 128 + SIGKILL, and the machine runs what comes next.
/// A vfork child killed while another of its threads lives hands its parent's instance back:
/// the parent resumes and reaps it as killed by `SIGKILL`, instead of the run ending with 137.
#[tokio::test]
async fn a_vfork_child_killed_with_a_live_thread_resumes_the_parent() {
    let (status, _) = run(
        Machine::new(),
        r#"
  (module
    (import "env" "memory" (memory 1 2 shared))
    (import "wasixv2" "clone" (func $clone (param i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "thread_spawn" (func $thread_spawn (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "getpid" (func $getpid (result i32)))
    (import "wasixv2" "kill" (func $kill (param i32 i32) (result i32)))
    (import "wasixv2" "waitid" (func $wait (param i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (import "wasixv2" "futex_time64" (func $futex (param i32 i32 i32 i32 i32 i32) (result i32)))
    ;; `thread-spawn` with `clone`-style arguments, of which only the flags matter here: they go
    ;; into `clone_args` at 0xf000, with a stack below it and an empty `thread-start` at 0xf100.
    (global (export "__stack_pointer") (mut i32) (i32.const 0xe000))
    (global (export "__tls_base") (mut i32) (i32.const 0))
    (func $spawn (param $flags i32) (param i32 i32 i32 i32) (result i32)
      (i64.store (i32.const 0xf000) (i64.extend_i32_u (local.get $flags)))
      (i64.store (i32.const 0xf028) (i64.const 0xe000))
      (i64.store (i32.const 0xf030) (i64.const 0x1000))
      (call $thread_spawn (i32.const 0xf000) (i32.const 64) (i32.const 0xf100) (i32.const 8)))
    (export "memory" (memory 0))
    (tag $continued (param i32))
    (func (export "wasixv2_vfork_return") (param i32)
      (throw $continued (local.get 0)))
    (func (export "wasixv2_thread_start") (param i32 i32)
      ;; FUTEX_WAIT_PRIVATE, untimed
      (drop (call $futex (i32.const 400) (i32.const 128) (i32.const 0) (i32.const 0)
                         (i32.const 0) (i32.const 0))))
    (func (export "_start") (local $pid i32)
      (block $parent (result i32)
        (try_table (catch $continued $parent)
          ;; CLONE_VM | CLONE_VFORK | SIGCHLD
          (drop (call $clone (i32.const 0x4111) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)))
          ;; the child: a thread that waits for ever, then SIGKILL
          (if (i32.lt_s (call $spawn (i32.const 0x10f00) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)) (i32.const 0))
            (then (call $exit (i32.const 101))))
          (drop (call $kill (call $getpid) (i32.const 9)))
          (call $exit (i32.const 102)))
        unreachable)
      (local.set $pid)
      ;; P_PID, WEXITED: si_code (CLD_KILLED is 2) and si_status of the returned siginfo
      (if (i32.lt_s (call $wait (i32.const 1) (local.get $pid) (i32.const 512) (i32.const 4) (i32.const 0)) (i32.const 0))
        (then (call $exit (i32.const 103))))
      (if (i32.ne (i32.load (i32.const 520)) (i32.const 2)) (then (call $exit (i32.const 104))))
      (call $exit (i32.load (i32.const 532)))
      unreachable))
"#,
    )
    .await;
    assert_eq!(status, 9);
}

/// A fork with `CLONE_VFORK` in an instrumented module: its `clone` is the wrapper that the
/// asyncify configuration puts around the import, a dynamic async import. The guest unwinds,
/// both sides rewind into the wrapper, and the parent's `clone` returns the child's pid only
/// once the child is done with its copy of the memory. The child sleeps before it writes, so
/// a `clone` that returned early would write "p" first.
///
/// The module is instrumented by hand: `_start` keeps nothing across the call, so unwinding
/// is returning and rewinding is calling `clone` again.
#[tokio::test]
async fn a_vfork_in_an_instrumented_module_returns_once_its_child_is_done() {
    let (status, out) = run(
        Machine::new(),
        r#"
  (module
    (import "wasixv2" "clone" (func $clone (param i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "clock_nanosleep_time64" (func $sleep (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
    (import "wasixv2" "waitid" (func $wait (param i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 2 64)
    (global (export "__stack_pointer") (mut i32) (i32.const 65536))
    (global $state (mut i32) (i32.const 0))
    (func (export "asyncify_start_unwind") (param i32) (global.set $state (i32.const 1)))
    (func (export "asyncify_stop_unwind") (global.set $state (i32.const 0)))
    (func (export "asyncify_start_rewind") (param i32) (global.set $state (i32.const 2)))
    (func (export "asyncify_stop_rewind") (global.set $state (i32.const 0)))
    (func (export "asyncify_get_state") (result i32) (global.get $state))
    (data (i32.const 16) "cp")
    ;; 100 ms, as a kernel timespec
    (data (i32.const 32) "\00\00\00\00\00\00\00\00\00\e1\f5\05\00\00\00\00")
    (func (export "_start") (local $pid i32)
      ;; CLONE_VFORK | SIGCHLD, without CLONE_VM
      (local.set $pid
        (call $clone (i32.const 0x4011) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)))
      ;; unwinding: back to the host, which copies the instance and rewinds both sides
      (if (i32.eq (global.get $state) (i32.const 1)) (then (return)))
      (if (i32.lt_s (local.get $pid) (i32.const 0)) (then (call $exit (i32.const 101))))
      (if (i32.eqz (local.get $pid))
        (then
          ;; the child: CLOCK_MONOTONIC
          (drop (call $sleep (i32.const 1) (i32.const 0) (i32.const 32) (i32.const 0)))
          (drop (call $write (i32.const 1) (i32.const 16) (i32.const 1)))
          (call $exit (i32.const 5))))
      (drop (call $write (i32.const 1) (i32.const 17) (i32.const 1)))
      ;; P_PID, WEXITED: si_code (CLD_EXITED is 1) and si_status of the returned siginfo
      (if (i32.lt_s (call $wait (i32.const 1) (local.get $pid) (i32.const 512) (i32.const 4) (i32.const 0)) (i32.const 0))
        (then (call $exit (i32.const 103))))
      (if (i32.ne (i32.load (i32.const 520)) (i32.const 1)) (then (call $exit (i32.const 104))))
      (call $exit (i32.load (i32.const 532)))
      unreachable))
"#,
    )
    .await;
    assert_eq!((status, out.as_slice()), (5, &b"cp"[..]));
}

#[tokio::test]
async fn shutdown_ends_every_process() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let machine = std::rc::Rc::new(Machine::new());
            let wasm = wat::parse_str(BLOCK_WAT).unwrap();
            let stdout = Arc::new(Capture::default());
            let run = tokio::task::spawn_local({
                let (machine, stdio) = (machine.clone(), stdio(&stdout));
                async move { machine.run(&wasm, stdio).await }
            });
            ready(&stdout).await;
            let deadline = std::time::Duration::from_secs(10);
            tokio::time::timeout(deadline, machine.shutdown())
                .await
                .expect("shutdown returned");
            assert_eq!(run.await.unwrap().unwrap(), 128 + 9);
            let (status, out) = run_on(&machine, UNAME_WAT).await;
            assert_eq!(
                (status, out.as_slice()),
                (1, &b"localhost 7.2.0-wasixv2"[..])
            );
        })
        .await;
}

/// The guest cannot finish the write by itself. Shutdown must wait until
/// the worker has actually dropped the pending write.
#[tokio::test]
async fn shutdown_drains_a_dropped_guest_parked_in_host_output() {
    struct Blocked(tokio::sync::Notify, tokio::sync::Notify);
    impl ByteSink for Blocked {
        fn write<'a>(&'a self, _: &'a [u8]) -> LocalFuture<'a, io::Result<usize>> {
            struct Done<'a>(&'a tokio::sync::Notify);
            impl Drop for Done<'_> {
                fn drop(&mut self) {
                    self.0.notify_one();
                }
            }
            Box::pin(async move {
                let _done = Done(&self.1);
                self.0.notify_one();
                std::future::pending().await
            })
        }
    }

    tokio::task::LocalSet::new()
        .run_until(async {
            let machine = Machine::new();
            let wasm = wat::parse_str(BLOCK_WAT).unwrap();
            let sink = Arc::new(Blocked(Default::default(), Default::default()));
            let mut io = Stdio::from_fns(|_| {}, |_| {});
            io.stdout = sink.clone();
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                tokio::select! {
                    result = machine.run(&wasm, io) => panic!("early exit: {result:?}"),
                    () = sink.0.notified() => {}
                }
                machine.shutdown().await;
                tokio::select! {
                    biased;
                    () = sink.1.notified() => {}
                    () = std::future::ready(()) => panic!("shutdown left a pending write"),
                }
            })
            .await
            .expect("guest stopped");
        })
        .await;
}

/// A run whose future is dropped kills its process, which `shutdown` then finds gone.
#[tokio::test]
async fn a_dropped_run_kills_its_process() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let machine = Machine::new();
            let wasm = wat::parse_str(BLOCK_WAT).unwrap();
            let stdout = Arc::new(Capture::default());
            // The run's future is dropped once the guest waits.
            tokio::select! {
                _ = machine.run(&wasm, stdio(&stdout)) => panic!("the guest never exits"),
                () = ready(&stdout) => {}
            }
            let deadline = std::time::Duration::from_secs(10);
            tokio::time::timeout(deadline, machine.shutdown())
                .await
                .expect("shutdown returned");
        })
        .await;
}

/// Calls that never wait, as a busy guest makes them: `getpid`, `clock_gettime64`, `getuid` and a
/// private `FUTEX_WAKE` that finds nobody waiting.
const READY_CALLS: &str = r#"
        (drop (call $getpid))
        (drop (call $clock_gettime (i32.const 1) (i32.const 64)))
        (drop (call $getuid))
        (drop (call $futex (i32.const 400) (i32.const 129) (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 0)))"#;

/// A guest on shared memory that runs [`READY_CALLS`] `rounds` times, prints `ready`, then makes
/// `block`, which waits for ever, in a loop.
fn ready_then(rounds: u32, block: &str) -> String {
    format!(
        r#"
  (module
    (import "env" "memory" (memory 1 1 shared))
    (import "wasixv2" "getpid" (func $getpid (result i32)))
    (import "wasixv2" "getuid" (func $getuid (result i32)))
    (import "wasixv2" "clock_gettime64" (func $clock_gettime (param i32 i32) (result i32)))
    (import "wasixv2" "futex_time64" (func $futex (param i32 i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "pipe2" (func $pipe2 (param i32 i32) (result i32)))
    (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
    (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
    (import "wasixv2" "clock_nanosleep_time64" (func $sleep (param i32 i32 i32 i32) (result i32)))
    (export "memory" (memory 0))
    (data (i32.const 16) "ready\n")
    ;; 1000 s, as a kernel timespec
    (data (i32.const 32) "\e8\03\00\00\00\00\00\00\00\00\00\00\00\00\00\00")
    (func (export "_start") (local $n i32)
      (block $done
        (loop $again
          (br_if $done (i32.ge_u (local.get $n) (i32.const {rounds})))
          {READY_CALLS}
          (local.set $n (i32.add (local.get $n) (i32.const 1)))
          (br $again)))
      (drop (call $write (i32.const 1) (i32.const 16) (i32.const 6)))
      (loop $forever
        {block}
        (br $forever))))
"#
    )
}

/// Runs `wasm` from a `LocalSet` of the test's one thread, waits for `ready`, then ends it with
/// `end` from a task on that same thread. The guest runs on a host thread of its own, so that
/// task runs whatever the guest does.
async fn end_on_the_same_executor(wasm: Vec<u8>, end: impl AsyncFnOnce(&Machine)) -> i32 {
    tokio::task::LocalSet::new()
        .run_until(async {
            let machine = std::rc::Rc::new(Machine::new());
            let stdout = Arc::new(Capture::default());
            let run = tokio::task::spawn_local({
                let (machine, stdio) = (machine.clone(), stdio(&stdout));
                async move { machine.run(&wasm, stdio).await }
            });
            let deadline = std::time::Duration::from_secs(10);
            tokio::time::timeout(deadline, async {
                ready(&stdout).await;
                end(&machine).await;
                run.await.unwrap().unwrap()
            })
            .await
            .expect("the guest ended")
        })
        .await
}

/// A guest that only makes calls that never wait does not hold up the thread that runs it:
/// `shutdown` and a signal, sent from a task on that thread, end it. Each round of calls spins
/// 63 times as well. Nothing in the guest yields, so this needs the guest on a host thread of
/// its own and the engine's interrupt, which kills it.
#[tokio::test]
async fn shutdown_ends_a_busy_guest_on_the_same_executor() {
    let busy = ready_then(
        0,
        &format!(
            r#"{READY_CALLS}
        (i32.store (i32.const 128) (i32.const 63))
        (loop $spin
          (i32.store (i32.const 128) (i32.sub (i32.load (i32.const 128)) (i32.const 1)))
          (br_if $spin (i32.load (i32.const 128))))"#
        ),
    );
    let wasm = wat::parse_str(&busy).unwrap();
    let status = end_on_the_same_executor(wasm, async |machine| machine.shutdown().await).await;
    assert_eq!(status, 128 + 9);
    let wasm = wat::parse_str(&busy).unwrap();
    let status = end_on_the_same_executor(wasm, async |machine| machine.signal(15).unwrap()).await;
    assert_eq!(status, 128 + 15);
}

/// After many calls that never wait, a call that does still waits interruptibly: `shutdown`
/// ends a guest blocked in a pipe `read`, a `nanosleep` and a `FUTEX_WAIT`, and a signal ends
/// the blocked `read`.
#[tokio::test]
async fn shutdown_ends_guests_blocked_after_ready_calls() {
    let blocks = [
        // A pipe with its write end open and nothing in it.
        r#"(drop (call $pipe2 (i32.const 96) (i32.const 0)))
           (drop (call $read (i32.load (i32.const 96)) (i32.const 128) (i32.const 8)))"#,
        r#"(drop (call $sleep (i32.const 1) (i32.const 0) (i32.const 32) (i32.const 0)))"#,
        // FUTEX_WAIT_PRIVATE while the word is 0, with no timeout.
        r#"(drop (call $futex (i32.const 404) (i32.const 128) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)))"#,
    ];
    for block in blocks {
        let wasm = wat::parse_str(ready_then(1000, block)).unwrap();
        let status = end_on_the_same_executor(wasm, async |machine| machine.shutdown().await).await;
        assert_eq!(status, 128 + 9, "{block}");
    }
    let wasm = wat::parse_str(ready_then(1000, blocks[0])).unwrap();
    let status = end_on_the_same_executor(wasm, async |machine| machine.signal(15).unwrap()).await;
    assert_eq!(status, 128 + 15);
}

/// The same for a guest blocked in the wait instruction, which sleeps in the engine's own
/// queue until wasixcc lowers it to a futex wait. The engine's interrupt wakes that sleep.
#[tokio::test]
async fn shutdown_ends_a_guest_blocked_in_an_atomic_wait_after_ready_calls() {
    let block = r#"(drop (memory.atomic.wait32 (i32.const 408) (i32.const 0) (i64.const -1)))"#;
    let wasm = wat::parse_str(ready_then(1000, block)).unwrap();
    let status = end_on_the_same_executor(wasm, async |machine| machine.shutdown().await).await;
    assert_eq!(status, 128 + 9);
}

/// A guest that prints `ready`, then spins without a syscall on its main thread and, with
/// `threads`, on a second thread too, which spins before `ready`.
fn spinning(threads: bool) -> String {
    let spawn = if threads {
        r#"(if (i32.lt_s (call $spawn (i32.const 0x10f00) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)) (i32.const 0))
        (then (call $exit (i32.const 1))))
      (block $up
        (loop $wait
          (br_if $up (i32.atomic.load (i32.const 408)))
          (br $wait)))"#
    } else {
        ""
    };
    format!(
        r#"
  (module
    (import "env" "memory" (memory 1 1 shared))
    (import "wasixv2" "thread_spawn" (func $thread_spawn (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    ;; `thread-spawn` with `clone`-style arguments, of which only the flags matter here: they go
    ;; into `clone_args` at 0xf000, with a stack below it and an empty `thread-start` at 0xf100.
    (global (export "__stack_pointer") (mut i32) (i32.const 0xe000))
    (global (export "__tls_base") (mut i32) (i32.const 0))
    (func $spawn (param $flags i32) (param i32 i32 i32 i32) (result i32)
      (i64.store (i32.const 0xf000) (i64.extend_i32_u (local.get $flags)))
      (i64.store (i32.const 0xf028) (i64.const 0xe000))
      (i64.store (i32.const 0xf030) (i64.const 0x1000))
      (call $thread_spawn (i32.const 0xf000) (i32.const 64) (i32.const 0xf100) (i32.const 8)))
    (export "memory" (memory 0))
    (data (i32.const 16) "ready\n")
    (func $spin (loop $forever (br $forever)))
    (func (export "wasixv2_thread_start") (param i32 i32)
      (i32.atomic.store (i32.const 408) (i32.const 1))
      (call $spin))
    (func (export "_start")
      {spawn}
      (drop (call $write (i32.const 1) (i32.const 16) (i32.const 6)))
      (call $spin)))
"#
    )
}

/// An engine whose modules poll for the interrupt through which a kill ends a guest that makes
/// no syscalls (docs/architecture/execution.md#force-kill).
fn interruptible_engine() -> wasmer::Engine {
    #[cfg(all(not(target_arch = "wasm32"), not(target_os = "windows")))]
    {
        use wasmer::sys::{CompilerConfig as _, Cranelift, EngineBuilder};
        let mut config = Cranelift::default();
        config.enable_host_interrupts(true);
        EngineBuilder::new(config).engine().into()
    }
    #[cfg(not(all(not(target_arch = "wasm32"), not(target_os = "windows"))))]
    wasmer::Engine::default()
}

/// Admits `wasm` on a guest thread of its own, waits for `ready`, then ends it with `end` from
/// the test's thread, and returns the run's status.
async fn end_from_another_thread(
    wasm: &[u8],
    end: impl AsyncFnOnce(&wasix_runtime::Run, &Machine) -> Result<i32, String>,
) -> i32 {
    let machine = Arc::new(Machine::new());
    let stdout = Arc::new(Capture::default());
    let engine = interruptible_engine();
    let module = wasix_runtime::load(&engine, wasm).unwrap();
    let config = wasix_runtime::ProcessConfig {
        args: vec![],
        env: vec![],
        stdio: stdio(&stdout),
    };
    let run = wasix_runtime::spawn(machine.clone(), engine, module, config)
        .await
        .unwrap();
    let deadline = std::time::Duration::from_secs(10);
    tokio::time::timeout(deadline, async {
        ready(&stdout).await;
        end(&run, &machine).await.unwrap()
    })
    .await
    .expect("the guest ended")
}

/// A guest that spins without a syscall, on one thread or two, ends by `Run::kill`,
/// `Machine::shutdown`, SIGKILL and a SIGTERM it leaves at the default, sent from another
/// thread: the engine interrupts its code.
#[tokio::test]
#[cfg_attr(
    not(unix),
    ignore = "needs the engine to interrupt a busy guest: docs/architecture/execution.md#busy-guests"
)]
async fn a_busy_guest_ends_by_kills_from_another_thread() {
    for threads in [false, true] {
        let wasm = wat::parse_str(spinning(threads)).unwrap();
        let kill = end_from_another_thread(&wasm, async |run, _| run.kill().await).await;
        assert_eq!(kill, 128 + 9, "Run::kill, threads: {threads}");
        let shutdown = end_from_another_thread(&wasm, async |run, machine| {
            machine.shutdown().await;
            run.wait().await
        })
        .await;
        assert_eq!(shutdown, 128 + 9, "Machine::shutdown, threads: {threads}");
        for signal in [9, 15] {
            let status = end_from_another_thread(&wasm, async |run, _| {
                run.signaller().signal(signal).unwrap();
                run.wait().await
            })
            .await;
            assert_eq!(status, 128 + signal, "signal {signal}, threads: {threads}");
        }
    }
}

/// `shutdown` from another thread ends a guest blocked in the wait instruction: the engine's
/// interrupt wakes it.
#[tokio::test]
#[cfg_attr(
    not(unix),
    ignore = "needs the engine to interrupt a busy guest: docs/architecture/execution.md#busy-guests"
)]
async fn a_guest_in_an_atomic_wait_ends_by_shutdown_from_another_thread() {
    let block = r#"(drop (memory.atomic.wait32 (i32.const 408) (i32.const 0) (i64.const -1)))"#;
    let wasm = wat::parse_str(ready_then(1000, block)).unwrap();
    let status = end_from_another_thread(&wasm, async |run, machine| {
        machine.shutdown().await;
        run.wait().await
    })
    .await;
    assert_eq!(status, 128 + 9);
}

/// The group's exit ends the wait of a thread blocked in the wait instruction, in the engine's
/// own queue, where no syscall returns: the kernel kicks each task it kills, which interrupts the
/// store the task runs on. The thread makes a syscall first, which gives its task the kick.
#[cfg(unix)]
#[tokio::test]
async fn exit_group_ends_a_thread_blocked_in_an_atomic_wait() {
    let deadline = std::time::Duration::from_secs(10);
    let run = run(
        Machine::new(),
        r#"
  (module
    (import "env" "memory" (memory 1 1 shared))
    (import "wasixv2" "thread_spawn" (func $spawn (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "futex_time64" (func $futex (param i32 i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (global (export "__stack_pointer") (mut i32) (i32.const 0xe000))
    (global (export "__tls_base") (mut i32) (i32.const 0))
    (export "memory" (memory 0))
    (func (export "wasixv2_thread_start") (param i32 i32)
      ;; ready, then FUTEX_WAKE_PRIVATE on 408, then the instruction on 404, forever
      (i32.atomic.store (i32.const 408) (i32.const 1))
      (drop (call $futex (i32.const 408) (i32.const 129) (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 0)))
      (drop (memory.atomic.wait32 (i32.const 404) (i32.const 0) (i64.const -1)))
      unreachable)
    (func (export "_start")
      (i64.store (i32.const 0xf000) (i64.const 0x10f00))
      (i64.store (i32.const 0xf028) (i64.const 0xe000))
      (i64.store (i32.const 0xf030) (i64.const 0x1000))
      (if (i32.lt_s (call $spawn (i32.const 0xf000) (i32.const 64) (i32.const 0xf100) (i32.const 8)) (i32.const 0))
        (then (call $exit (i32.const 1))))
      ;; FUTEX_WAIT_PRIVATE on 408 until the thread is ready
      (block $ready
        (loop $again
          (br_if $ready (i32.atomic.load (i32.const 408)))
          (drop (call $futex (i32.const 408) (i32.const 128) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)))
          (br $again)))
      (call $exit (i32.const 7))
      unreachable))
"#,
    );
    let (status, _) = tokio::time::timeout(deadline, run)
        .await
        .expect("the group's exit ended the thread's wait");
    assert_eq!(status, 7);
}

/// A `FUTEX_WAKE` and a `memory.atomic.notify` each end the wait of a thread blocked in it: the
/// main thread wakes until a call reports one waiter woken, so the thread was waiting, not about
/// to wait. Exits with 0, or the number of the check that failed.
#[tokio::test]
async fn futex_wake_and_notify_end_waits_of_another_thread() {
    let deadline = std::time::Duration::from_secs(10);
    let run = run(
        Machine::new(),
        r#"
  (module
    (import "env" "memory" (memory 1 1 shared))
    (import "wasixv2" "thread_spawn" (func $thread_spawn (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "futex_time64" (func $futex (param i32 i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (import "wasixv2" "exit" (func $exit_thread (param i32)))
    ;; `thread-spawn` with `clone`-style arguments, of which only the flags matter here: they go
    ;; into `clone_args` at 0xf000, with a stack below it and an empty `thread-start` at 0xf100.
    (global (export "__stack_pointer") (mut i32) (i32.const 0xe000))
    (global (export "__tls_base") (mut i32) (i32.const 0))
    (func $spawn (param $flags i32) (param i32 i32 i32 i32) (result i32)
      (i64.store (i32.const 0xf000) (i64.extend_i32_u (local.get $flags)))
      (i64.store (i32.const 0xf028) (i64.const 0xe000))
      (i64.store (i32.const 0xf030) (i64.const 0x1000))
      (call $thread_spawn (i32.const 0xf000) (i32.const 64) (i32.const 0xf100) (i32.const 8)))
    (export "memory" (memory 0))
    (func (export "wasixv2_thread_start") (param i32 i32)
      ;; FUTEX_WAIT_PRIVATE on 400, then the instruction on 404, each once
      (drop (call $futex (i32.const 400) (i32.const 128) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)))
      (drop (memory.atomic.wait32 (i32.const 404) (i32.const 0) (i64.const -1)))
      (i32.atomic.store (i32.const 408) (i32.const 1))
      (drop (call $futex (i32.const 408) (i32.const 129) (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 0)))
      (call $exit_thread (i32.const 0)))
    (func (export "_start")
      (if (i32.lt_s (call $spawn (i32.const 0x10f00) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)) (i32.const 0))
        (then (call $exit (i32.const 1))))
      ;; FUTEX_WAKE_PRIVATE until it woke the thread
      (loop $again
        (br_if $again (i32.eqz (call $futex (i32.const 400) (i32.const 129) (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 0)))))
      (loop $again
        (br_if $again (i32.eqz (memory.atomic.notify (i32.const 404) (i32.const 1)))))
      (block $done
        (loop $again
          (br_if $done (i32.atomic.load (i32.const 408)))
          (drop (call $futex (i32.const 408) (i32.const 128) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)))
          (br $again)))
      (call $exit (i32.const 0))
      unreachable))
"#,
    );
    let (status, _) = tokio::time::timeout(deadline, run)
        .await
        .expect("the guest ended");
    assert_eq!(status, 0);
}

/// A `memory.atomic.notify` traps as the instruction does: one that is not aligned ends the
/// guest with `SIGBUS`, and one out of bounds with `SIGSEGV`.
#[tokio::test]
async fn a_notify_that_traps_ends_the_guest_with_its_signal() {
    for (addr, signal) in [(401, 7), (65536, 11)] {
        let wat = format!(
            r#"
  (module
    (import "env" "memory" (memory 1 1 shared))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (export "memory" (memory 0))
    (func (export "_start")
      (drop (memory.atomic.notify (i32.const {addr}) (i32.const 1)))
      (call $exit (i32.const 0))
      unreachable))
"#
        );
        let (status, _) = run(Machine::new(), &wat).await;
        assert_eq!(status, 128 + signal, "notify at {addr}");
    }
}

/// Wait futures subscribe to an admitted owner; canceling one does not stop it.
#[tokio::test]
async fn admitted_wait_cancellation_preserves_the_owner_and_repeated_waits() {
    let machine = Arc::new(Machine::new());
    let stdout = Arc::new(Capture::default());
    let engine = wasmer::Engine::default();
    let module = wasix_runtime::load(&engine, &wat::parse_str(BLOCK_WAT).unwrap()).unwrap();
    let run = wasix_runtime::spawn(
        machine,
        engine,
        module,
        wasix_runtime::ProcessConfig {
            args: vec![],
            env: vec![],
            stdio: stdio(&stdout),
        },
    )
    .await
    .unwrap();
    assert!(run.id() > 0);
    ready(&stdout).await;
    {
        let waiting = run.wait();
        tokio::pin!(waiting);
        assert!(futures_util::poll!(&mut waiting).is_pending());
    }
    run.signaller().signal(15).unwrap();
    let (first, second) = futures_util::future::join(run.wait(), run.wait()).await;
    assert_eq!(first.unwrap(), 143);
    assert_eq!(second.unwrap(), 143);
    assert_eq!(run.wait().await.unwrap(), 143);
}

/// Runs `wat` on `machine` and returns its exit status and stdout.
async fn run_on(machine: &Machine, wat: &str) -> (i32, Vec<u8>) {
    let wasm = wat::parse_str(wat).expect("valid test module");
    let stdout = Arc::new(Capture::default());
    let status = machine.run(&wasm, stdio(&stdout)).await.unwrap();
    let stdout = stdout.0.lock().unwrap().clone();
    (status, stdout)
}

/// Maps a page `PROT_NONE`, then exits with the first check that went wrong, or 0: `write` from
/// it and `uname` into it fail with `EFAULT`, the guest's own store there goes through (wasm
/// has no page protection), and once `mprotect` makes it read-only, `write` from it works and
/// `uname` into it still faults.
const PROT_NONE_WAT: &str = r#"
  (module
    (import "wasixv2" "mmap" (func $mmap (param i32 i32 i32 i32 i32 i64) (result i32)))
    (import "wasixv2" "mprotect" (func $mprotect (param i32 i32 i32) (result i32)))
    (import "wasixv2" "uname" (func $uname (param i32) (result i32)))
    (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit_group (param i32)))
    (memory (export "memory") 1)
    (func $check (param $got i32) (param $want i32) (param $code i32)
      (if (i32.ne (local.get $got) (local.get $want))
        (then (call $exit_group (local.get $code)))))
    (func (export "_start") (local $page i32)
      ;; PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS.
      (local.set $page
        (call $mmap (i32.const 0) (i32.const 65536) (i32.const 0) (i32.const 0x22)
          (i32.const -1) (i64.const 0)))
      (call $check (i32.lt_s (local.get $page) (i32.const 0)) (i32.const 0) (i32.const 1))
      (call $check (call $write (i32.const 1) (local.get $page) (i32.const 4)) (i32.const -14)
        (i32.const 2))
      (call $check (call $uname (local.get $page)) (i32.const -14) (i32.const 3))
      (i32.store (local.get $page) (i32.const 0x6b6f))
      (call $check (call $mprotect (local.get $page) (i32.const 65536) (i32.const 1))
        (i32.const 0) (i32.const 4))
      (call $check (call $write (i32.const 1) (local.get $page) (i32.const 2)) (i32.const 2)
        (i32.const 5))
      (call $check (call $uname (local.get $page)) (i32.const -14) (i32.const 6))
      (call $exit_group (i32.const 0))
      unreachable))
"#;

/// The kernel's copies fault on pages the address space keeps from them, as Linux's
/// `copy_from_user` and `copy_to_user` do; the guest's own loads and stores do not.
#[tokio::test]
async fn copies_fault_on_pages_the_page_map_keeps_from_them() {
    let (status, out) = run(Machine::new(), PROT_NONE_WAT).await;
    assert_eq!((status, out.as_slice()), (0, &b"ok"[..]));
}

// Root upper tests use the same node operations as vfs-overlay's copy-up tests.
#[cfg(unix)]
mod root_upper {
    mod restart;
    use super::*;
    use wlk_vfs::{NewKind, NewNode, Node, OpenOptions};

    async fn write(dir: &Arc<dyn Node>, name: &[u8], bytes: &[u8]) {
        let node = match dir.lookup(name).await {
            Ok(node) => node,
            Err(_) => dir
                .create(
                    name,
                    &NewNode {
                        umask: 0,
                        kind: NewKind::Regular,
                        mode: 0o644,
                        uid: 1,
                        gid: 1,
                        task: 0,
                        quota_exempt: false,
                    },
                )
                .await
                .unwrap(),
        };
        let handle = node
            .open(OpenOptions {
                write: true,
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(handle.write_at(bytes, 0).await.unwrap(), bytes.len());
    }

    async fn read(dir: &Arc<dyn Node>, name: &[u8]) -> Vec<u8> {
        let node = dir.lookup(name).await.unwrap();
        let handle = node
            .open(OpenOptions {
                read: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let mut bytes = vec![0; 256];
        let n = handle.read_at(&mut bytes, 0).await.unwrap();
        bytes.truncate(n);
        bytes
    }

    fn package(updated: bool) -> webc::v3::read::OwnedReader {
        use std::collections::BTreeMap;
        use webc::v3::{
            ChecksumAlgorithm, SignatureAlgorithm, Timestamps,
            write::{DirEntry, Directory, FileEntry, Writer},
        };
        let mut files = BTreeMap::new();
        for name in ["copy", "gone"] {
            files.insert(
                name.parse().unwrap(),
                DirEntry::File(FileEntry::borrowed(b"lower", Timestamps::default())),
            );
        }
        let mut empty = BTreeMap::new();
        if updated {
            empty.insert(
                "later".parse().unwrap(),
                DirEntry::File(FileEntry::borrowed(b"hidden", Timestamps::default())),
            );
        }
        files.insert(
            "empty".parse().unwrap(),
            DirEntry::Dir(Directory::new(empty, Timestamps::default())),
        );
        let mut writer = Writer::new(ChecksumAlgorithm::Sha256)
            .write_manifest(&Default::default())
            .unwrap()
            .write_atoms(BTreeMap::new())
            .unwrap();
        writer
            .write_volume("root", Directory::new(files, Timestamps::default()))
            .unwrap();
        webc::v3::read::OwnedReader::parse(writer.finish(SignatureAlgorithm::None).unwrap())
            .unwrap()
    }

    #[tokio::test]
    async fn host_root_upper_persists_copy_up_whiteouts_and_opaque_directories() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let upper = tempfile::tempdir().unwrap();
                for upper_first in [false, true] {
                    let mut machine = Machine::new();
                    if upper_first {
                        machine.set_root_upper_host_dir(upper.path()).await.unwrap();
                    }
                    machine
                        .mount_root_lower(&package(upper_first), "root")
                        .await
                        .unwrap();
                    if !upper_first {
                        machine.set_root_upper_host_dir(upper.path()).await.unwrap();
                    }
                    let root_path = machine.vfs().root();
                    let root = root_path.dentry.node();
                    if !upper_first {
                        write(root, b"new", b"created").await;
                        write(root, b"copy", b"UPPER").await;
                        root.unlink(b"gone").await.unwrap();
                        root.rmdir(b"empty").await.unwrap();
                        root.create(
                            b"empty",
                            &NewNode {
                                umask: 0,
                                kind: NewKind::Directory,
                                mode: 0o755,
                                uid: 1,
                                gid: 1,
                                task: 0,
                                quota_exempt: false,
                            },
                        )
                        .await
                        .unwrap();
                        let etc = root.lookup(b"etc").await.unwrap();
                        write(&etc, b"hostname", b"persistent-hostname").await;
                    }
                    assert_eq!(read(root, b"new").await, b"created");
                    assert_eq!(read(root, b"copy").await, b"UPPER");
                    assert_eq!(
                        root.lookup(b"gone").await.err(),
                        Some(wlk_vfs::Errno::ENOENT)
                    );
                    assert_eq!(
                        root.lookup(b"empty")
                            .await
                            .unwrap()
                            .lookup(b"later")
                            .await
                            .err(),
                        Some(wlk_vfs::Errno::ENOENT)
                    );
                    assert_eq!(
                        read(&root.lookup(b"etc").await.unwrap(), b"hostname").await,
                        b"persistent-hostname"
                    );
                    // Submounts are rebuilt on each machine and don't populate the upper.
                    let cred = wlk_vfs::Cred::root();
                    let cx = wlk_vfs::Ctx {
                        cred: &cred,
                        root: &root_path,
                        umask: 0,
                        task: 0,
                        leases: None,
                    };
                    for name in ["proc", "dev", "tmp"] {
                        let mounted = machine
                            .vfs()
                            .lookup(&cx, &root_path, name.as_bytes(), Default::default())
                            .await
                            .unwrap();
                        assert_ne!(mounted.mnt.id, root_path.mnt.id, "{name} is mounted");
                        if name == "tmp" {
                            assert!(mounted.dentry.node().lookup(b"ephemeral").await.is_err());
                            write(mounted.dentry.node(), b"ephemeral", b"temporary").await;
                        }
                        assert!(!upper.path().join(name).exists());
                    }
                }
                assert_eq!(std::fs::read(upper.path().join("copy")).unwrap(), b"UPPER");
            })
            .await;
    }

    #[tokio::test]
    async fn replacing_root_upper_does_not_demote_the_previous_upper() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let first = tempfile::tempdir().unwrap();
                let second = tempfile::tempdir().unwrap();
                std::fs::write(first.path().join("old"), b"old").unwrap();
                let mut machine = Machine::new();
                machine.set_root_upper_host_dir(first.path()).await.unwrap();
                machine
                    .set_root_upper_host_dir(second.path())
                    .await
                    .unwrap();
                let root = machine.vfs().root();
                assert_eq!(
                    root.dentry.node().lookup(b"old").await.err(),
                    Some(wlk_vfs::Errno::ENOENT)
                );
                assert!(root.dentry.node().lookup(b"etc").await.is_ok());
                let fs = Machine::new().vfs().root().mnt.sb().fs.clone();
                machine.mount("/volume", fs.clone(), false).await.unwrap();
                assert_eq!(
                    machine.set_root_upper(fs).await.unwrap_err().raw_os_error(),
                    Some(16)
                );
                assert_eq!(
                    machine
                        .set_root_upper_host_dir(first.path())
                        .await
                        .unwrap_err()
                        .raw_os_error(),
                    Some(16)
                );
            })
            .await;
    }
    #[tokio::test]
    async fn root_upper_counts_the_skeleton_and_requires_no_signaller() {
        tokio::task::LocalSet::new()
            .run_until(async {
                use wlk_vfs_overlay::MAX_LOWERS;
                let upper = tempfile::tempdir().unwrap();
                let mut machine = Machine::new();
                let layer = machine.package_layer(&package(false), "root").unwrap();
                machine
                    .mount_root_layers(vec![layer.clone(); MAX_LOWERS])
                    .await
                    .unwrap();
                assert!(machine.set_root_upper_host_dir(upper.path()).await.is_err());
                // The failed configuration left the original root usable.
                assert_eq!(
                    read(machine.vfs().root().dentry.node(), b"copy").await,
                    b"lower"
                );

                let mut machine = Machine::new();
                machine.set_root_upper_host_dir(upper.path()).await.unwrap();
                machine
                    .mount_root_layers(vec![layer.clone(); MAX_LOWERS - 1])
                    .await
                    .unwrap();
                assert!(machine.mount_root_layers([layer]).await.is_err());
                // Replacing an upper consumes no additional lower slot.
                machine.set_root_upper_host_dir(upper.path()).await.unwrap();
                let _signaller = machine.signaller();
                assert_eq!(
                    machine
                        .set_root_upper_host_dir(upper.path())
                        .await
                        .unwrap_err()
                        .raw_os_error(),
                    Some(16)
                );
            })
            .await;
    }
}
#[derive(Default)]
struct MemoryBudget {
    used: std::sync::atomic::AtomicU64,
    limit: std::sync::atomic::AtomicU64,
    charges: Mutex<Vec<u64>>,
}
impl MemoryBudget {
    fn new(limit: u64) -> Arc<Self> {
        Arc::new(Self {
            limit: std::sync::atomic::AtomicU64::new(limit),
            ..Self::default()
        })
    }
    fn used(&self) -> u64 {
        self.used.load(std::sync::atomic::Ordering::Relaxed)
    }
}
impl wasix_runtime::MemoryBudget for MemoryBudget {
    fn charge(&self, bytes: u64) -> Result<(), wasix_runtime::BudgetExceeded> {
        use std::sync::atomic::Ordering::Relaxed;
        self.used
            .try_update(Relaxed, Relaxed, |n| {
                n.checked_add(bytes)
                    .filter(|&n| n <= self.limit.load(Relaxed))
            })
            .map_err(|_| wasix_runtime::BudgetExceeded)?;
        self.charges.lock().unwrap().push(bytes);
        Ok(())
    }
    fn release(&self, bytes: u64) {
        assert!(
            self.used
                .fetch_sub(bytes, std::sync::atomic::Ordering::Relaxed)
                >= bytes
        );
    }
}

#[tokio::test]
async fn machine_memory_budget_covers_filesystems_and_writable_layers_once() {
    use wlk_abi::OpenFlags;
    use wlk_vfs::{Cred, Ctx, LookupFlags, OpenHow};
    let budget = MemoryBudget::new(u64::MAX);
    let machine = Machine::builder()
        .memory_budget(budget.clone())
        .try_build()
        .unwrap();
    assert!(machine.memory_budget().is_some());
    let layer = machine
        .commands_layer([("hello".to_string(), b"hello".to_vec().into())])
        .unwrap()
        .unwrap();
    machine.mount_layer("/layer", &layer, true).await.unwrap();
    {
        let vfs = machine.vfs();
        let root = vfs.root();
        let cred = Cred::root();
        let cx = Ctx {
            cred: &cred,
            root: &root,
            umask: 0,
            task: 0,
            leases: None,
        };
        let how = OpenHow {
            flags: OpenFlags::O_CREAT | OpenFlags::O_RDWR,
            mode: 0o600,
            lookup: LookupFlags::follow(),
        };
        for path in [
            b"/new".as_slice(),
            b"/tmp/new",
            b"/dev/shm/new",
            b"/dev/new",
            b"/layer/new",
        ] {
            let baseline = budget.used();
            let file = vfs.open(&cx, &root, path, &how).await.unwrap();
            assert_eq!(budget.used(), baseline + 1024, "inode: {path:?}");
            file.write_at(b"x", 0).await.unwrap();
            assert_eq!(budget.used(), baseline + 1024 + 4096, "block: {path:?}");
            file.write_at(b"y", 1).await.unwrap();
            assert_eq!(budget.used(), baseline + 1024 + 4096);
            file.set_size(0).await.unwrap();
            assert_eq!(budget.used(), baseline + 1024);
            drop(file);
            vfs.unlink(&cx, &root, path).await.unwrap();
            // VFS dentry caching may retain the empty inode until machine drop.
        }
    }
    machine.shutdown().await;
    drop(machine);
    assert_eq!(budget.used(), 0);
}

#[test]
fn machine_memory_budget_refuses_initial_layout_without_leaking() {
    for limit in [0, 1024, 8192, 32768] {
        let budget = MemoryBudget::new(limit);
        let result = Machine::builder().memory_budget(budget.clone()).try_build();
        assert!(result.is_err(), "limit {limit} unexpectedly admitted boot");
        assert_eq!(result.err().unwrap().raw_os_error(), Some(28)); // ENOSPC
        assert_eq!(budget.used(), 0);
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[tokio::test]
async fn machine_memory_budget_covers_memfd_and_anonymous_shared_objects() {
    let budget = MemoryBudget::new(u64::MAX);
    let machine = Machine::builder()
        .memory_budget(budget.clone())
        .try_build()
        .unwrap();
    budget.charges.lock().unwrap().clear();
    let wat = r#"(module
      (import "wasixv2" "memfd_create" (func $memfd (param i32 i32) (result i32)))
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "close" (func $close (param i32) (result i32)))
      (import "wasixv2" "mmap" (func $mmap (param i32 i32 i32 i32 i32 i64) (result i32)))
      (import "wasixv2" "munmap" (func $munmap (param i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit (param i32)))
      (memory (export "memory") 1)
      (data (i32.const 16) "name\00")
      (func (export "_start") (local $fd i32) (local $p i32)
        (local.set $fd (call $memfd (i32.const 16) (i32.const 0)))
        (if (i32.lt_s (local.get $fd) (i32.const 0)) (then (call $exit (i32.const 1))))
        (if (i32.ne (call $write (local.get $fd) (i32.const 16) (i32.const 1)) (i32.const 1))
          (then (call $exit (i32.const 2))))
        (drop (call $close (local.get $fd)))
        (local.set $p (call $mmap (i32.const 0) (i32.const 65536) (i32.const 3) (i32.const 0x21) (i32.const -1) (i64.const 0)))
        (if (i32.lt_s (local.get $p) (i32.const 0)) (then (call $exit (i32.const 3))))
        (drop (call $munmap (local.get $p) (i32.const 65536)))
        (call $exit (i32.const 0))))"#;
    assert_eq!(run(machine, wat).await.0, 0);
    let charges = budget.charges.lock().unwrap();
    assert!(charges.contains(&1024), "memfd inode: {charges:?}");
    assert!(charges.contains(&4096), "memfd block: {charges:?}");
    assert!(
        !charges.contains(&65536),
        "anonymous mapping is already engine-charged: {charges:?}"
    );
    assert_eq!(budget.used(), 0);
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[tokio::test]
async fn machine_memory_budget_refusal_is_enospc_for_files_and_enomem_for_shared_objects() {
    let budget = MemoryBudget::new(u64::MAX);
    let machine = Machine::builder()
        .memory_budget(budget.clone())
        .try_build()
        .unwrap();
    budget
        .limit
        .store(budget.used() + 1024, std::sync::atomic::Ordering::Relaxed);
    let wat = r#"(module
      (import "wasixv2" "openat" (func $open (param i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "shmget" (func $shmget (param i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit (param i32)))
      (memory (export "memory") 1)
      (data (i32.const 16) "/tmp/full\00")
      (func (export "_start") (local $fd i32)
        (local.set $fd (call $open (i32.const -100) (i32.const 16) (i32.const 65) (i32.const 384)))
        (if (i32.lt_s (local.get $fd) (i32.const 0)) (then (call $exit (i32.const 1))))
        (if (i32.ne (call $write (local.get $fd) (i32.const 16) (i32.const 1)) (i32.const -28))
          (then (call $exit (i32.const 2))))
        (if (i32.ne (call $shmget (i32.const 0) (i32.const 65536) (i32.const 384)) (i32.const -12))
          (then (call $exit (i32.const 3))))
        (call $exit (i32.const 0))))"#;
    assert_eq!(run(machine, wat).await.0, 0);
    assert_eq!(budget.used(), 0);
}

#[cfg(any(target_os = "linux", target_os = "android"))]
#[tokio::test]
async fn sysv_shm_stays_charged_until_removed_and_detached() {
    let budget = MemoryBudget::new(u64::MAX);
    let machine = Machine::builder().memory_budget(budget.clone()).build();
    let wasm = wat::parse_str(r#"(module
      (import "wasixv2" "shmget" (func $get (param i32 i32 i32) (result i32)))
      (import "wasixv2" "shmat" (func $attach (param i32 i32 i32) (result i32)))
      (import "wasixv2" "shmctl" (func $ctl (param i32 i32 i32) (result i32)))
      (import "wasixv2" "shmdt" (func $detach (param i32) (result i32)))
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit (param i32)))
      (memory (export "memory") 1)
      (func $sample (drop (call $write (i32.const 1) (i32.const 16) (i32.const 1))))
      (func (export "_start") (local $id i32) (local $addr i32)
        (call $sample)
        (local.set $id (call $get (i32.const 0) (i32.const 65536) (i32.const 384)))
        (if (i32.lt_s (local.get $id) (i32.const 0)) (then (call $exit (i32.const 1))))
        (call $sample)
        (local.set $addr (call $attach (local.get $id) (i32.const 0) (i32.const 0)))
        (if (i32.lt_s (local.get $addr) (i32.const 0)) (then (call $exit (i32.const 2))))
        (call $sample)
        (if (call $ctl (local.get $id) (i32.const 0) (i32.const 0)) (then (call $exit (i32.const 3))))
        (call $sample)
        (if (call $detach (local.get $addr)) (then (call $exit (i32.const 4))))
        (call $sample)
        (call $exit (i32.const 0))))"#).unwrap();
    let samples = Arc::new(Mutex::new(Vec::new()));
    let stdio = Stdio::from_fns(
        {
            let (samples, budget) = (samples.clone(), budget.clone());
            move |_| samples.lock().unwrap().push(budget.used())
        },
        |_| {},
    );
    assert_eq!(machine.run(&wasm, stdio).await.unwrap(), 0);
    let samples = samples.lock().unwrap();
    let start = samples[0];
    let charged = start + 65536;
    assert_eq!(*samples, [start, charged, charged, charged, start]);
}

#[test]
fn embedder_default_root_can_share_the_machine_budget_before_population() {
    let host: Arc<dyn wasix_runtime::Host> = Arc::new(wasix_runtime::TokioHost::default());
    let budget = MemoryBudget::new(u64::MAX);
    let root = wasix_runtime::default_root(
        &host,
        "",
        &Credentials::default(),
        Uname::default().release(),
        Some(budget.clone()),
    )
    .unwrap();
    assert!(budget.used() > 1024);
    let machine = wasix_runtime::MachineBuilder::new(host.clone())
        .root(root)
        .memory_budget(budget.clone())
        .try_build()
        .unwrap();
    drop(machine);
    assert_eq!(budget.used(), 0);
    budget
        .limit
        .store(1024, std::sync::atomic::Ordering::Relaxed);
    assert!(
        wasix_runtime::default_root(
            &host,
            "",
            &Credentials::default(),
            Uname::default().release(),
            Some(budget.clone()),
        )
        .is_err()
    );
    assert_eq!(budget.used(), 0);
}

#[tokio::test]
async fn memory_budget_survives_root_upper_and_layer_reboots() {
    use wlk_abi::OpenFlags;
    use wlk_vfs::{Cred, Ctx, LookupFlags, OpenHow};
    let host: Arc<dyn wasix_runtime::Host> = Arc::new(wasix_runtime::TokioHost::default());
    let budget = MemoryBudget::new(u64::MAX);
    let mut machine = wasix_runtime::MachineBuilder::new(host.clone())
        .memory_budget(budget.clone())
        .try_build()
        .unwrap();
    let upper = wlk_vfs_mem::MemFs::new(Arc::new(wlk_kernel::HostClock(host)), 0o755, 1, 1)
        .try_with_memory_budget(machine.memory_budget().unwrap().clone())
        .unwrap();
    machine.set_root_upper(Arc::new(upper)).await.unwrap();
    let baseline = budget.used();
    machine
        .install_commands([("hello".into(), b"hello".to_vec().into())])
        .await
        .unwrap();
    assert_eq!(
        budget.used(),
        baseline,
        "reboot releases the previous kernel's tmpfs instances"
    );
    {
        let vfs = machine.vfs();
        let root = vfs.root();
        let cred = Cred::root();
        let cx = Ctx {
            cred: &cred,
            root: &root,
            umask: 0,
            task: 0,
            leases: None,
        };
        let how = OpenHow {
            flags: OpenFlags::O_CREAT | OpenFlags::O_RDWR,
            mode: 0o600,
            lookup: LookupFlags::follow(),
        };
        for path in [b"/new".as_slice(), b"/tmp/new", b"/dev/shm/new"] {
            let before = budget.used();
            let file = vfs.open(&cx, &root, path, &how).await.unwrap();
            file.write_at(b"x", 0).await.unwrap();
            assert_eq!(budget.used(), before + 1024 + 4096, "{path:?}");
        }
    }
    machine.shutdown().await;
    drop(machine);
    assert_eq!(budget.used(), 0);
}

/// Arms `ITIMER_REAL` for 100 s, which starts the kernel's timer driver, and exits with
/// `setitimer`'s result.
const ITIMER_WAT: &str = r#"
  (module
    (import "wasixv2" "setitimer" (func $setitimer (param i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit_group (param i32)))
    (memory (export "memory") 1)
    ;; struct __kernel_old_itimerval: it_interval 0, it_value 100 s.
    (data (i32.const 16) "\00\00\00\00\00\00\00\00\64\00\00\00\00\00\00\00")
    (func (export "_start")
      (call $exit_group (call $setitimer (i32.const 0) (i32.const 16) (i32.const 0)))))
"#;

/// A host whose threads, the kernel's drivers here, are counted while they run.
struct DriverHost {
    host: wasix_runtime::TokioHost,
    running: Arc<std::sync::atomic::AtomicUsize>,
}

struct Running(Arc<std::sync::atomic::AtomicUsize>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

impl wasix_runtime::Host for DriverHost {
    fn realtime(&self) -> std::time::Duration {
        wasix_runtime::Host::realtime(&self.host)
    }
    fn monotonic(&self) -> std::time::Duration {
        wasix_runtime::Host::monotonic(&self.host)
    }
    fn sleep(&self, duration: std::time::Duration) -> LocalFuture<'_, ()> {
        wasix_runtime::Host::sleep(&self.host, duration)
    }
    fn sleep_until(&self, deadline: std::time::Duration) -> LocalFuture<'_, ()> {
        wasix_runtime::Host::sleep_until(&self.host, deadline)
    }
    fn random(&self, buf: &mut [u8]) {
        wasix_runtime::Host::random(&self.host, buf);
    }
    fn executor(&self) -> &dyn wasix_runtime::Executor {
        self
    }
}

impl wasix_runtime::Executor for DriverHost {
    fn spawn_local(&self, future: LocalFuture<'static, ()>) {
        wasix_runtime::Executor::spawn_local(&self.host, future);
    }
    fn spawn_blocking(&self, work: Box<dyn FnOnce() + Send>) -> LocalFuture<'static, ()> {
        wasix_runtime::Executor::spawn_blocking(&self.host, work)
    }
    fn spawn_thread(&self, start: wasix_runtime::ThreadStart) -> io::Result<()> {
        self.running
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        let running = Running(self.running.clone());
        wasix_runtime::Executor::spawn_thread(
            &self.host,
            Box::new(move || {
                let run = start();
                Box::pin(async move {
                    let _running = running;
                    run.await;
                })
            }),
        )
    }
}

/// A signaller does not keep a dropped machine's kernel alive, so the kernel's timer driver
/// ends with the machine. An embedder that holds a signaller until its host threads end
/// would otherwise wait for the driver forever.
#[tokio::test]
async fn a_signaller_does_not_keep_the_timer_driver_of_a_dropped_machine() {
    let running = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let host = Arc::new(DriverHost {
        host: wasix_runtime::TokioHost::default(),
        running: running.clone(),
    });
    let machine = wasix_runtime::MachineBuilder::new(host)
        .task_executor(Arc::new(wasix_runtime::TokioHost::default()))
        .build();
    let signaller = machine.signaller();
    let stdio = Stdio {
        stdin: Arc::new(EmptySource),
        stdout: Arc::new(Capture::default()),
        stderr: Arc::new(Capture::default()),
    };
    let wasm = wat::parse_str(ITIMER_WAT).unwrap();
    let status = machine.run(&wasm, stdio).await.unwrap();
    assert_eq!(status, 0, "setitimer succeeds");
    assert_eq!(
        running.load(std::sync::atomic::Ordering::Acquire),
        1,
        "the armed timer started the driver"
    );
    machine.shutdown().await;
    drop(machine);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while running.load(std::sync::atomic::Ordering::Acquire) != 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the timer driver outlived its machine");
    // Nothing runs any more: signalling the machine that is gone does nothing.
    signaller.signal(15).unwrap();
    assert!(!signaller.signal_foreground(15).unwrap());
    signaller.console_hangup();
}

/// Runs the module `wasm` on a new machine, returning how the run ended and its stdout.
async fn try_run(wasm: &[u8]) -> (Result<i32, wasix_runtime::RunError>, Vec<u8>) {
    let stdout = Arc::new(Capture::default());
    let result = Machine::new().run(wasm, stdio(&stdout)).await;
    let stdout = stdout.0.lock().unwrap().clone();
    (result, stdout)
}

/// A vfork child starts with `__tls_base` at `tls` with `CLONE_SETTLS`, else at its parent's;
/// whatever the child leaves there, the parent's is back by the time `wasixv2_vfork_return`
/// runs. The child exits with 1 when its TLS base was right, and the parent adds 2 when its own
/// was restored.
#[tokio::test]
async fn a_vfork_child_has_its_tls_base_and_the_parent_gets_its_own_back() {
    // (extra flags, the TLS base the child must start with)
    let cases = [(0, 0x1230), (0x80000 /* CLONE_SETTLS */, 0x5670)];
    for (settls, tls) in cases {
        let wat = format!(
            r#"
  (module
    (import "wasixv2" "clone" (func $clone (param i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "waitid" (func $wait (param i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    (global (export "__stack_pointer") (mut i32) (i32.const 0x8000))
    (global $tls (export "__tls_base") (mut i32) (i32.const 0))
    (tag $continued (param i32))
    (func (export "wasixv2_vfork_return") (param i32)
      (i32.store (i32.const 0x300) (global.get $tls))
      (throw $continued (local.get 0)))
    (func (export "_start") (local $pid i32) (local $ok i32)
      (global.set $tls (i32.const 0x1230))
      (block $parent (result i32)
        (try_table (catch $continued $parent)
          ;; CLONE_VM | CLONE_VFORK | SIGCHLD
          (drop (call $clone (i32.const {flags}) (i32.const 0) (i32.const 0) (i32.const 0x5670)
                             (i32.const 0)))
          ;; the child
          (local.set $ok (i32.eq (global.get $tls) (i32.const {tls})))
          (global.set $tls (i32.const 0x9990))
          (call $exit (local.get $ok)))
        unreachable)
      (local.set $pid)
      ;; P_PID, WEXITED: si_status of the returned siginfo
      (if (i32.lt_s (call $wait (i32.const 1) (local.get $pid) (i32.const 512) (i32.const 4) (i32.const 0)) (i32.const 0))
        (then (call $exit (i32.const 100))))
      (call $exit (i32.add (i32.load (i32.const 532))
        (i32.shl (i32.eq (i32.load (i32.const 0x300)) (i32.const 0x1230)) (i32.const 1))))
      unreachable))
"#,
            flags = 0x4111 | settls,
        );
        let (status, _) = run(Machine::new(), &wat).await;
        assert_eq!(status, 3, "CLONE_SETTLS {settls:#x}");
    }
}

/// A fork child of an instrumented module starts with `__tls_base` at `tls` with
/// `CLONE_SETTLS`, else at its parent's, and the parent's stays. The child exits with 1 when
/// its TLS base is right, and the parent adds 2 when its own is.
///
/// The module is instrumented by hand, as in
/// [`a_vfork_in_an_instrumented_module_returns_once_its_child_is_done`].
#[tokio::test]
async fn a_fork_child_has_its_tls_base() {
    // (extra flags, the TLS base the child must start with)
    let cases = [(0, 0x1230), (0x80000 /* CLONE_SETTLS */, 0x5670)];
    for (settls, tls) in cases {
        let wat = format!(
            r#"
  (module
    (import "wasixv2" "clone" (func $clone (param i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "waitid" (func $wait (param i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 2 64)
    (global (export "__stack_pointer") (mut i32) (i32.const 65536))
    (global $tls (export "__tls_base") (mut i32) (i32.const 0))
    (global $state (mut i32) (i32.const 0))
    (func (export "asyncify_start_unwind") (param i32) (global.set $state (i32.const 1)))
    (func (export "asyncify_stop_unwind") (global.set $state (i32.const 0)))
    (func (export "asyncify_start_rewind") (param i32) (global.set $state (i32.const 2)))
    (func (export "asyncify_stop_rewind") (global.set $state (i32.const 0)))
    (func (export "asyncify_get_state") (result i32) (global.get $state))
    (func (export "_start") (local $pid i32)
      (global.set $tls (i32.const 0x1230))
      ;; SIGCHLD, without CLONE_VM
      (local.set $pid
        (call $clone (i32.const {flags}) (i32.const 0) (i32.const 0) (i32.const 0x5670)
                     (i32.const 0)))
      (if (i32.eq (global.get $state) (i32.const 1)) (then (return)))
      (if (i32.lt_s (local.get $pid) (i32.const 0)) (then (call $exit (i32.const 100))))
      (if (i32.eqz (local.get $pid))
        (then (call $exit (i32.eq (global.get $tls) (i32.const {tls})))))
      ;; P_PID, WEXITED: si_status of the returned siginfo
      (if (i32.lt_s (call $wait (i32.const 1) (local.get $pid) (i32.const 512) (i32.const 4) (i32.const 0)) (i32.const 0))
        (then (call $exit (i32.const 101))))
      (call $exit (i32.add (i32.load (i32.const 532))
        (i32.shl (i32.eq (global.get $tls) (i32.const 0x1230)) (i32.const 1))))
      unreachable))
"#,
            flags = 0x11 | settls,
        );
        let (status, _) = run(Machine::new(), &wat).await;
        assert_eq!(status, 3, "CLONE_SETTLS {settls:#x}");
    }
}

/// While any signal delivery is active on a task, `context-switch` and `context-destroy` are
/// `EOPNOTSUPP`, also in a handler on a context other than the main one: in a handler, in a
/// handler nested in it, and in the outer one after the nested one returned. Once the last
/// delivery ended, or a handler left its delivery with an exception (as `siglongjmp` does), the
/// context switches back to the main one, which destroys it. Exits with the number of the
/// first failed check, or 0.
#[tokio::test]
async fn signal_deliveries_keep_contexts_in_place_until_the_last_one_ends() {
    let wat = r#"
  (module
    (import "wasixv2" "signal_callback_register" (func $register (param i32 i32) (result i32)))
    (import "wasixv2" "rt_sigaction" (func $sigaction (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "getpid" (func $getpid (result i32)))
    (import "wasixv2" "kill" (func $kill (param i32 i32) (result i32)))
    (import "wasixv2" "context_create" (func $create (param i32 i32) (result i32)))
    (import "wasixv2" "context_switch" (func $switch (param i64) (result i32)))
    (import "wasixv2" "context_destroy" (func $destroy (param i64) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    (global (export "__stack_pointer") (mut i32) (i32.const 0x8000))
    (table (export "__indirect_function_table") 3 funcref)
    (elem (i32.const 1) $trampoline $entry)
    (tag $jump)
    ;; The context's id is at 0x300; while 0x308 is set, a handler leaves with $jump.
    (func $id (result i64) (i64.load (i32.const 0x300)))
    (func $raise (param $signo i32) (drop (call $kill (call $getpid) (local.get $signo))))
    (func $trampoline (param $signo i32) (param i32 i32)
      (if (i32.load (i32.const 0x308)) (then (throw $jump)))
      (if (i32.eq (local.get $signo) (i32.const 10))
        (then
          (i32.store (i32.const 0x100) (call $switch (i64.const 0)))
          (i32.store (i32.const 0x104) (call $destroy (call $id)))
          ;; SIGUSR2 is not blocked here: its delivery nests in this one.
          (call $raise (i32.const 12))
          (i32.store (i32.const 0x110) (call $switch (i64.const 0)))
          (i32.store (i32.const 0x114) (call $destroy (call $id))))
        (else
          (i32.store (i32.const 0x108) (call $switch (call $id)))
          (i32.store (i32.const 0x10c) (call $destroy (call $id))))))
    ;; The context: SIGUSR1 (with SIGUSR2 nested), then SIGUSR2 jumping out of its handler.
    (func $entry
      (call $raise (i32.const 10))
      (i32.store (i32.const 0x308) (i32.const 1))
      (block $jumped
        (try_table (catch $jump $jumped)
          (call $raise (i32.const 12)))
        (call $exit (i32.const 20)))
      (i32.store (i32.const 0x118) (i32.const 1))
      (drop (call $switch (i64.const 0)))
      unreachable)
    (func $expect (param $got i32) (param $want i32) (param $check i32)
      (if (i32.ne (local.get $got) (local.get $want)) (then (call $exit (local.get $check)))))
    (func (export "_start")
      (call $expect (call $register (i32.const 1) (i32.const 0)) (i32.const 0) (i32.const 1))
      ;; SIGUSR1 and SIGUSR2 to the handler at table index 2.
      (i32.store (i32.const 0x200) (i32.const 2))
      (call $expect (call $sigaction (i32.const 10) (i32.const 0x200) (i32.const 0) (i32.const 8))
                    (i32.const 0) (i32.const 2))
      (call $expect (call $sigaction (i32.const 12) (i32.const 0x200) (i32.const 0) (i32.const 8))
                    (i32.const 0) (i32.const 3))
      (call $expect (call $create (i32.const 2) (i32.const 0x300)) (i32.const 0) (i32.const 4))
      (call $expect (call $switch (call $id)) (i32.const 0) (i32.const 5))
      ;; Back from the context.
      (call $expect (i32.load (i32.const 0x100)) (i32.const -95) (i32.const 6))
      (call $expect (i32.load (i32.const 0x104)) (i32.const -95) (i32.const 7))
      (call $expect (i32.load (i32.const 0x108)) (i32.const -95) (i32.const 8))
      (call $expect (i32.load (i32.const 0x10c)) (i32.const -95) (i32.const 9))
      (call $expect (i32.load (i32.const 0x110)) (i32.const -95) (i32.const 10))
      (call $expect (i32.load (i32.const 0x114)) (i32.const -95) (i32.const 11))
      (call $expect (i32.load (i32.const 0x118)) (i32.const 1) (i32.const 12))
      (call $expect (call $destroy (call $id)) (i32.const 0) (i32.const 13))
      (call $exit (i32.const 0))
      unreachable))
"#;
    let (status, _) = run(Machine::new(), wat).await;
    assert_eq!(status, 0, "failed check");
}

/// `stack-save` is `EOPNOTSUPP` in a module without asyncify instrumentation. In an
/// instrumented one, an unwritable snapshot fails the save with `EFAULT`; an unwritable `val`
/// fails the `stack-save` that a `stack-restore` resumes with `EFAULT`; and with both writable,
/// the resumed save returns 1 with `val` written. Each guest exits with the number of its first
/// failed check, or 0.
///
/// The instrumented module is instrumented by hand: `_start` keeps its progress in memory, so
/// unwinding is returning and rewinding is calling `_start` again, which goes back to the same
/// `stack-save`.
#[tokio::test]
async fn stack_save_reports_unsupported_modules_and_faults() {
    let plain = r#"
  (module
    (import "wasixv2" "stack_save" (func $save (param i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    (global (export "__stack_pointer") (mut i32) (i32.const 0x8000))
    (func (export "_start")
      (call $exit (i32.ne (call $save (i32.const 0x100) (i32.const 0x200)) (i32.const -95)))
      unreachable))
"#;
    let instrumented = r#"
  (module
    (import "wasixv2" "stack_save" (func $save (param i32 i32) (result i32)))
    (import "wasixv2" "stack_restore" (func $restore (param i32 i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 2 64)
    (global (export "__stack_pointer") (mut i32) (i32.const 65536))
    (global $state (mut i32) (i32.const 0))
    (func (export "asyncify_start_unwind") (param i32) (global.set $state (i32.const 1)))
    (func (export "asyncify_stop_unwind") (global.set $state (i32.const 0)))
    (func (export "asyncify_start_rewind") (param i32) (global.set $state (i32.const 2)))
    (func (export "asyncify_stop_rewind") (global.set $state (i32.const 0)))
    (func (export "asyncify_get_state") (result i32) (global.get $state))
    (func $expect (param $got i32) (param $want i32) (param $check i32)
      (if (i32.ne (local.get $got) (local.get $want)) (then (call $exit (local.get $check)))))
    ;; The step at 0x300: which `stack-save` `_start` is at.
    (func $step (result i32) (i32.load (i32.const 0x300)))
    (func $next (i32.store (i32.const 0x300) (i32.add (call $step) (i32.const 1))))
    (func (export "_start") (local $ret i32)
      (if (i32.eqz (call $step))
        (then
          ;; the snapshot ends past the memory's end
          (local.set $ret (call $save (i32.const -16) (i32.const 0x200)))
          (if (i32.eq (global.get $state) (i32.const 1)) (then (return)))
          (call $expect (local.get $ret) (i32.const -14) (i32.const 1))
          (call $next)))
      (if (i32.eq (call $step) (i32.const 1))
        (then
          (local.set $ret (call $save (i32.const 0x100) (i32.const -4)))
          (if (i32.eq (global.get $state) (i32.const 1)) (then (return)))
          (if (i32.eqz (local.get $ret))
            (then (call $restore (i32.const 0x100) (i32.const 7)) unreachable))
          (call $expect (local.get $ret) (i32.const -14) (i32.const 2))
          (call $next)))
      (if (i32.eq (call $step) (i32.const 2))
        (then
          (local.set $ret (call $save (i32.const 0x100) (i32.const 0x200)))
          (if (i32.eq (global.get $state) (i32.const 1)) (then (return)))
          (if (i32.eqz (local.get $ret))
            (then (call $restore (i32.const 0x100) (i32.const 7)) unreachable))
          (call $expect (local.get $ret) (i32.const 1) (i32.const 3))
          (call $expect (i32.load (i32.const 0x200)) (i32.const 7) (i32.const 4))
          (call $next)))
      (call $exit (i32.const 0))
      unreachable))
"#;
    for (name, wat) in [("plain", plain), ("instrumented", instrumented)] {
        let (status, _) = run(Machine::new(), wat).await;
        assert_eq!(status, 0, "{name}: failed check");
    }
}

/// `startup-get` checks the buffer's alignment first (`EINVAL`), then its length (`ERANGE`, as
/// `getcwd`); the size `startup-size` reports is enough for the retry. Exits with the number of
/// the first failed check, or 0.
#[tokio::test]
async fn startup_get_refuses_unaligned_and_short_buffers() {
    let wat = r#"
  (module
    (import "wasixv2" "startup_size" (func $size (result i32)))
    (import "wasixv2" "startup_get" (func $get (param i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    (func $expect (param $got i32) (param $want i32) (param $check i32)
      (if (i32.ne (local.get $got) (local.get $want)) (then (call $exit (local.get $check)))))
    (func (export "_start") (local $size i32)
      (local.set $size (call $size))
      (call $expect (i32.lt_s (local.get $size) (i32.const 16)) (i32.const 0) (i32.const 1))
      (call $expect (i32.and (local.get $size) (i32.const 15)) (i32.const 0) (i32.const 2))
      ;; unaligned, and short as well: the alignment is checked first
      (call $expect (call $get (i32.const 0x408) (i32.const 0)) (i32.const -22) (i32.const 3))
      (call $expect (call $get (i32.const 0x400) (i32.const 0)) (i32.const -34) (i32.const 4))
      (call $expect (call $get (i32.const 0x400) (i32.sub (local.get $size) (i32.const 1)))
                    (i32.const -34) (i32.const 5))
      (call $expect (call $get (i32.const 0x400) (local.get $size)) (i32.const 0) (i32.const 6))
      (call $exit (i32.const 0))
      unreachable))
"#;
    let (status, _) = run(Machine::new(), wat).await;
    assert_eq!(status, 0, "failed check");
}

/// `signal-callback-register` is `EOPNOTSUPP` for a module without `__stack_pointer`, which a
/// delivery sets: no handler could ever run. With it, a trampoline registers.
#[tokio::test]
async fn signal_callback_register_needs_a_stack_pointer() {
    // (the stack pointer export, if any; what registering returns)
    let cases = [
        (
            r#"(global (export "__stack_pointer") (mut i32) (i32.const 0x8000))"#,
            0,
        ),
        ("", -95),
    ];
    for (stack_pointer, want) in cases {
        let wat = format!(
            r#"
  (module
    (import "wasixv2" "signal_callback_register" (func $register (param i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    {stack_pointer}
    (table (export "__indirect_function_table") 2 funcref)
    (elem (i32.const 1) $trampoline)
    (func $trampoline (param i32 i32 i32))
    (func (export "_start")
      (call $exit (i32.ne (call $register (i32.const 1) (i32.const 0)) (i32.const {want})))
      unreachable))
"#
        );
        let (status, _) = run(Machine::new(), &wat).await;
        assert_eq!(status, 0, "{stack_pointer:?}");
    }
}

/// A module whose `wasixv2_thread_start` has another type than the ABI declares does not start:
/// its wasm start function, which exits, never runs. With the declared type, it does: its exit
/// ends the instantiation.
#[tokio::test]
async fn a_mistyped_declared_export_fails_before_the_start_function_runs() {
    for (params, mistyped) in [("i32 i32", false), ("i32", true)] {
        let wat = format!(
            r#"
  (module
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    (global (export "__stack_pointer") (mut i32) (i32.const 0x8000))
    (global (export "__tls_base") (mut i32) (i32.const 0))
    (func $started (call $exit (i32.const 7)))
    (start $started)
    (func (export "wasixv2_thread_start") (param {params}) unreachable)
    (func (export "_start") (call $exit (i32.const 0)) unreachable))
"#
        );
        let wasm = wat::parse_str(&wat).unwrap();
        let (result, _) = try_run(&wasm).await;
        if mistyped {
            assert!(
                matches!(
                    &result,
                    Err(wasix_runtime::RunError::Exec(wasix_runtime::ExecError::ExportType(e)))
                        if e.name == "wasixv2_thread_start"
                ),
                "{result:?}"
            );
        } else {
            assert!(
                matches!(
                    &result,
                    Err(wasix_runtime::RunError::Exec(
                        wasix_runtime::ExecError::Instantiate(_)
                    ))
                ),
                "{result:?}"
            );
        }
    }
}

/// A `wasixv2` module with a descriptor of an unknown version, or with two descriptors, does
/// not run: its run fails with the descriptor's error, which names the version.
#[tokio::test]
async fn modules_with_a_refused_abi_descriptor_do_not_run() {
    use wasix_exec::descriptor::DescriptorError;
    /// A 24-byte descriptor of `version`: size, version, required and optional features.
    fn descriptor(version: u8) -> String {
        format!(
            r#"(@custom "wasixv2.abi" "\18\00\00\00\{version:02x}\00\00\00{zeros}")"#,
            zeros = r"\00".repeat(16)
        )
    }
    let module = |sections: &str| {
        let wat = format!(
            r#"
  (module
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    (func (export "_start") (call $exit (i32.const 0)) unreachable)
    {sections})
"#
        );
        wat::parse_str(&wat).unwrap()
    };
    let (status, _) = try_run(&module(&descriptor(1))).await;
    assert_eq!(status.unwrap(), 0, "a version 1 descriptor");

    let (result, _) = try_run(&module(&descriptor(2))).await;
    let error = result.unwrap_err();
    assert!(
        matches!(
            &error,
            wasix_runtime::RunError::Exec(wasix_runtime::ExecError::Descriptor(
                DescriptorError::UnknownVersion(2)
            ))
        ),
        "{error:?}"
    );
    assert!(error.to_string().contains("version 2"), "{error}");

    let twice = format!("{}\n{}", descriptor(1), descriptor(1));
    let (result, _) = try_run(&module(&twice)).await;
    assert!(
        matches!(
            &result,
            Err(wasix_runtime::RunError::Exec(
                wasix_runtime::ExecError::Descriptor(DescriptorError::Duplicate { .. })
            ))
        ),
        "{result:?}"
    );
}

/// Supplies what a dynamically linked main imports from `env` instead of exporting: a
/// `__stack_pointer` at 0x8000 and an `__indirect_function_table` of 3 slots, new for each
/// instance.
struct EnvGlobals;

impl wasix_runtime::InstantiationHook<wasix_runtime::MachineSyscalls> for EnvGlobals {
    fn provides_import(&self, namespace: &str, name: &str) -> bool {
        namespace == "env" && matches!(name, "__stack_pointer" | "__indirect_function_table")
    }

    fn prepare_imports(
        &self,
        _: &wasmer::Module,
        store: &mut wasmer::StoreMut<'_>,
        _: &wasmer::FunctionEnv<wasix_runtime::ExecEnv<wasix_runtime::MachineSyscalls>>,
        imports: &mut wasmer::Imports,
    ) -> Result<Option<Box<dyn wasix_runtime::InstanceAttachment>>, wasmer::RuntimeError> {
        let sp = wasmer::Global::new_mut(store, wasmer::Value::I32(0x8000))
            .map_err(|e| wasmer::RuntimeError::new(e.to_string()))?;
        let ty = wasmer::TableType::new(wasmer::Type::FuncRef, 3, None);
        let table = wasmer::Table::new(store, ty, wasmer::Value::FuncRef(None))?;
        imports.define("env", "__stack_pointer", sp);
        imports.define("env", "__indirect_function_table", table);
        Ok(None)
    }
}

/// A module that imports `__stack_pointer` and `__indirect_function_table` from `env`, as a
/// dynamically linked main does, gets its signals delivered on that stack pointer, and its
/// threads start with it at the top of their stacks. Each guest exits with the number of its
/// first failed check, or 0.
#[tokio::test]
async fn signals_and_threads_use_a_stack_pointer_and_table_imported_from_env() {
    let signal = r#"
  (module
    (import "env" "__stack_pointer" (global $sp (mut i32)))
    (import "env" "__indirect_function_table" (table 3 funcref))
    (import "wasixv2" "signal_callback_register" (func $register (param i32 i32) (result i32)))
    (import "wasixv2" "rt_sigaction" (func $sigaction (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "getpid" (func $getpid (result i32)))
    (import "wasixv2" "kill" (func $kill (param i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (memory (export "memory") 1)
    (elem (i32.const 1) $trampoline $handler)
    ;; Notes the stack pointer the handler runs with, below the frame.
    (func $trampoline (param i32 i32 i32) (i32.store (i32.const 0x100) (global.get $sp)))
    ;; Not called: the trampoline would call it.
    (func $handler (param i32))
    (func $expect (param $got i32) (param $want i32) (param $check i32)
      (if (i32.ne (local.get $got) (local.get $want)) (then (call $exit (local.get $check)))))
    (func (export "_start")
      (call $expect (call $register (i32.const 1) (i32.const 0)) (i32.const 0) (i32.const 1))
      ;; SIGUSR1 to the handler at table index 2: the trampoline runs as `kill` returns.
      (i32.store (i32.const 0x200) (i32.const 2))
      (call $expect (call $sigaction (i32.const 10) (i32.const 0x200) (i32.const 0) (i32.const 8))
                    (i32.const 0) (i32.const 2))
      (drop (call $kill (call $getpid) (i32.const 10)))
      (call $expect (i32.eqz (i32.load (i32.const 0x100))) (i32.const 0) (i32.const 3))
      (call $expect (i32.lt_u (i32.load (i32.const 0x100)) (i32.const 0x8000)) (i32.const 1)
                    (i32.const 4))
      (call $expect (global.get $sp) (i32.const 0x8000) (i32.const 5))
      (call $exit (i32.const 0))
      unreachable))
"#;
    // As in `thread_spawn_sets_the_stack_pointer_and_tls_base_of_the_new_task`, with the stack
    // pointer imported: the thread exits with 0 when it starts at the top of its stack.
    let thread = r#"
  (module
    (import "env" "memory" (memory 1 1 shared))
    (import "env" "__stack_pointer" (global $sp (mut i32)))
    (import "env" "__indirect_function_table" (table 3 funcref))
    (import "wasixv2" "thread_spawn" (func $spawn (param i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "futex_time64" (func $futex (param i32 i32 i32 i32 i32 i32) (result i32)))
    (import "wasixv2" "exit_group" (func $exit (param i32)))
    (global (export "__tls_base") (mut i32) (i32.const 0))
    (export "memory" (memory 0))
    (func (export "wasixv2_thread_start") (param i32 i32)
      (call $exit (i32.ne (global.get $sp) (i32.const 0xf000)))
      unreachable)
    (func (export "_start")
      (i64.store (i32.const 0xf000) (i64.const 0x10f00))
      (i64.store (i32.const 0xf028) (i64.const 0xe000))
      (i64.store (i32.const 0xf030) (i64.const 0x1000))
      (if (i32.lt_s (call $spawn (i32.const 0xf000) (i32.const 88) (i32.const 0xf100) (i32.const 8))
                    (i32.const 0))
        (then (call $exit (i32.const 2))))
      ;; FUTEX_WAIT_PRIVATE without a timeout: the thread's exit_group ends the wait.
      (drop (call $futex (i32.const 0x400) (i32.const 128) (i32.const 0) (i32.const 0)
                         (i32.const 0) (i32.const 0)))
      (call $exit (i32.const 3))
      unreachable))
"#;
    for (name, wat) in [("signal", signal), ("thread", thread)] {
        let machine = Machine::builder()
            .instantiation_hook(Arc::new(EnvGlobals))
            .build();
        let (status, _) = run(machine, wat).await;
        assert_eq!(status, 0, "{name}: failed check");
    }
}
