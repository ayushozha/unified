//! Bounded native loader proof using externally source-built C fixtures. Guest program
//! sources belong to wasix-tests; no compiled wasm is checked into this repository.
#![cfg(all(feature = "sys", feature = "tokio", not(target_arch = "wasm32")))]
#![recursion_limit = "256"]

use std::{
    io,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use wasix_runtime::{
    ByteSink, Credentials, EmptySource, Engine, LocalFuture, Machine, OwnedBuffer, ProcessConfig,
    Stdio,
};

#[derive(Default)]
struct Capture(Mutex<Vec<u8>>);
impl ByteSink for Capture {
    fn write<'a>(&'a self, data: &'a [u8]) -> LocalFuture<'a, io::Result<usize>> {
        self.0.lock().unwrap().extend_from_slice(data);
        Box::pin(async move { Ok(data.len()) })
    }
}

#[tokio::test]
#[ignore = "requires source-built EH/PIC native-plugin fixtures via WASIXV2_NATIVE_PLUGIN_DIR"]
async fn native_pic_plugin_with_existing_and_future_peers() {
    let directory =
        PathBuf::from(std::env::var_os("WASIXV2_NATIVE_PLUGIN_DIR").expect("fixture directory"));
    for file in ["plugin.so", "bad.so", "independent.so", "global.so"] {
        assert!(
            directory.join(file).is_file(),
            "missing source-built {file}"
        );
    }
    run_fixture(directory, "native plugin PASS:").await;
}

#[tokio::test]
#[ignore = "requires source-built EH/PIC cyclic fixtures via WASIXV2_NATIVE_CYCLES_DIR"]
async fn native_pic_cyclic_dependencies_with_existing_and_future_peers() {
    let directory =
        PathBuf::from(std::env::var_os("WASIXV2_NATIVE_CYCLES_DIR").expect("fixture directory"));
    for file in ["main.wasm", "cycle-a.so", "cycle-b.so"] {
        assert!(
            directory.join(file).is_file(),
            "missing source-built {file}"
        );
    }
    run_fixture(directory, "native cycles PASS:").await;
}

async fn run_fixture(directory: PathBuf, expected: &str) {
    run_fixture_image(directory, "main.wasm", expected, Vec::new()).await;
}

#[tokio::test]
#[ignore = "requires source-built startup fixtures via WASIXV2_NATIVE_STARTUP_DIR"]
async fn native_pic_startup_needed_and_preload_with_future_peers() {
    let directory =
        PathBuf::from(std::env::var_os("WASIXV2_NATIVE_STARTUP_DIR").expect("fixture directory"));
    for image in ["main.wasm", "main-preload-only.wasm"] {
        run_fixture_image(
            directory.clone(),
            image,
            if image == "main.wasm" {
                "native startup PASS:"
            } else {
                "native startup preload-only PASS:"
            },
            vec!["LD_PRELOAD=/startup-preload.so".into()],
        )
        .await;
    }
}

#[tokio::test]
#[ignore = "requires source-built main TLS fixtures via WASIXV2_NATIVE_MAIN_TLS_DIR"]
async fn native_pic_main_tls_code_imports_follow_each_threads_bootstrap() {
    let directory =
        PathBuf::from(std::env::var_os("WASIXV2_NATIVE_MAIN_TLS_DIR").expect("fixture directory"));
    for image in ["main.wasm", "main-late.wasm"] {
        run_fixture_image(directory.clone(), image, "main TLS PASS:", Vec::new()).await;
    }
}

async fn run_fixture_image(directory: PathBuf, image: &str, expected: &str, env: Vec<String>) {
    run_fixture_status(directory, image, expected, env, 0).await;
}

#[tokio::test]
#[ignore = "requires source-built LAZY fixtures via WASIXV2_NATIVE_LAZY_DIR"]
async fn native_pic_lazy_direct_functions_and_process_scoped_failure() {
    let directory =
        PathBuf::from(std::env::var_os("WASIXV2_NATIVE_LAZY_DIR").expect("fixture directory"));
    for (image, expected, status) in [
        ("main.wasm", "native lazy GLOBAL PASS:", 0),
        ("main-promotion.wasm", "native lazy PROMOTION PASS:", 0),
        ("main-scope.wasm", "native lazy SCOPE PASS:", 0),
        ("main-unresolved.wasm", "native lazy unresolved CALL:", 132),
    ] {
        run_fixture_status(directory.clone(), image, expected, Vec::new(), status).await;
    }
}

async fn run_fixture_status(
    directory: PathBuf,
    image: &str,
    expected: &str,
    env: Vec<String>,
    status: i32,
) {
    let wasm = std::fs::read(directory.join(image)).expect("source-built main");
    let local = tokio::task::LocalSet::new();
    let (result, out, err) = local
        .run_until(async {
            let stdout = Arc::new(Capture::default());
            let stderr = Arc::new(Capture::default());
            let mut machine = Machine::new();
            machine.mount_root_lower_host_dir(&directory).await.unwrap();
            let result = tokio::time::timeout(
                Duration::from_secs(60),
                machine.run_process(
                    &wasm,
                    ProcessConfig {
                        args: Vec::new(),
                        env,
                        stdio: Stdio {
                            stdin: Arc::new(EmptySource),
                            stdout: stdout.clone(),
                            stderr: stderr.clone(),
                        },
                    },
                ),
            )
            .await;
            let out = String::from_utf8_lossy(&stdout.0.lock().unwrap()).into_owned();
            let err = String::from_utf8_lossy(&stderr.0.lock().unwrap()).into_owned();
            // TokioHost's documented executor context includes Drop/retirement work.
            drop(machine);
            (result, out, err)
        })
        .await;
    tokio::time::timeout(Duration::from_secs(10), local)
        .await
        .expect("main executor cleanup drained");
    let result = result.expect("bounded native plugin execution");
    assert_eq!(
        result.unwrap(),
        status,
        "{image}: stdout: {out}\nstderr: {err}"
    );
    assert!(out.contains(expected), "stdout: {out}\nstderr: {err}");
}

// The tiny exec launcher follows retirement.rs's native exec proof. Startup C
// sources stay external; old/new environments deliberately name different files.
fn startup_exec_launcher(path: &str, preload: &str, secure: bool) -> Vec<u8> {
    let setid = if secure {
        r#"(import "wasixv2" "setresuid" (func $setid (param i32 i32 i32) (result i32)))"#
    } else {
        ""
    };
    let drop_privilege = if secure {
        "i32.const 0 i32.const 999 i32.const 0 call $setid if i32.const 88 call $exit end"
    } else {
        ""
    };
    wat::parse_str(format!(
        r#"(module
        {setid}
        (import "wasixv2" "execve" (func $exec (param i32 i32 i32) (result i32)))
        (import "wasixv2" "exit_group" (func $exit (param i32)))
        (memory (export "memory") 1)
        (data (i32.const 32) "\80\00\00\00\00\00\00\00")
        (data (i32.const 64) "\a0\00\00\00\00\00\00\00")
        (data (i32.const 128) "{path}\00")
        (data (i32.const 160) "LD_PRELOAD={preload}\00")
        (func (export "_start")
            {drop_privilege}
            i32.const 128 i32.const 32 i32.const 64 call $exec drop
            i32.const 37 call $exit))"#
    ))
    .unwrap()
}

#[tokio::test]
#[ignore = "requires source-built startup fixtures via WASIXV2_NATIVE_STARTUP_DIR"]
async fn native_startup_exec_uses_new_environment_and_existing_failure_boundary() {
    let directory =
        PathBuf::from(std::env::var_os("WASIXV2_NATIVE_STARTUP_DIR").expect("fixture directory"));
    for (path, preload, expected, secure) in [
        ("/main.wasm", "/startup-preload.so", 0, false),
        ("/main.wasm", "/missing-new.so", 139, false),
        ("/main.wasm", "/prepare-failure.so", 139, false),
        ("/secure-main.wasm", "/missing-new.so", 0, true),
        ("/missing-image.wasm", "/startup-preload.so", 37, false),
    ] {
        let local = tokio::task::LocalSet::new();
        let (result, out, err) = local
            .run_until(async {
                let stdout = Arc::new(Capture::default());
                let stderr = Arc::new(Capture::default());
                let mut machine = if secure {
                    Machine::builder().user(Credentials::new(0, 0)).build()
                } else {
                    Machine::new()
                };
                machine.mount_root_lower_host_dir(&directory).await.unwrap();
                let result = tokio::time::timeout(
                    Duration::from_secs(60),
                    machine.run_process(
                        &startup_exec_launcher(path, preload, secure),
                        ProcessConfig {
                            args: Vec::new(),
                            env: vec![
                                "LD_PRELOAD=/missing-old.so".into(),
                                "LD_LIBRARY_PATH=/missing-old-dir".into(),
                            ],
                            stdio: Stdio {
                                stdin: Arc::new(EmptySource),
                                stdout: stdout.clone(),
                                stderr: stderr.clone(),
                            },
                        },
                    ),
                )
                .await;
                let out = String::from_utf8_lossy(&stdout.0.lock().unwrap()).into_owned();
                let err = String::from_utf8_lossy(&stderr.0.lock().unwrap()).into_owned();
                drop(machine);
                (result, out, err)
            })
            .await;
        tokio::time::timeout(Duration::from_secs(10), local)
            .await
            .expect("startup exec cleanup");
        assert_eq!(
            result.unwrap().unwrap(),
            expected,
            "{path} / {preload}: {out} / {err}"
        );
        if expected == 0 {
            assert!(
                out.contains(if secure {
                    "native secure startup PASS:"
                } else {
                    "native startup PASS:"
                }),
                "{out} / {err}"
            );
        }
    }
}

const ENOEXEC: i32 = 8;
const EFAULT: i32 = 14;
const EINVAL: i32 = 22;
const ENAMETOOLONG: i32 = 36;
const EOPNOTSUPP: i32 = 95;
const RTLD_NOW: i32 = 2;
/// A bit outside `dl-flags`.
const RTLD_UNKNOWN: i32 = 8;
const RTLD_DEFAULT: &str = "(i32.const 0)";
const RTLD_MAIN: &str = "(i32.const 1)";
const RTLD_NEXT: &str = "(i32.const 0xffffffff)";

/// Where a [`loader_program`] keeps its strings and outputs: below its stack pointer, in its
/// initial memory.
const BASE: u32 = 0x1c000;
/// The strings of the program, NUL-terminated, from `BASE` on.
const STRINGS: [&str; 8] = [
    "probe",
    "backing",
    "/bin/mutating.so",
    "/bin/active.so",
    "side_value",
    "/bin/good.so",
    "/bin/bad-version.so",
    "/bin/bad-required.so",
];
/// A name of 5000 bytes, over the 4096-byte limit with its NUL.
const LONG: u32 = BASE + 0x400;
const HANDLE: u32 = BASE + 0x2000;
const ADDR: u32 = BASE + 0x2004;
const CTORS: u32 = BASE + 0x2008;
const ERR: u32 = BASE + 0x2100;

fn string(name: &str) -> u32 {
    let index = STRINGS.iter().position(|s| *s == name).unwrap();
    BASE + STRINGS[..index]
        .iter()
        .map(|s| s.len() as u32 + 1)
        .sum::<u32>()
}

/// What a [`LoaderCase`] expects of the `err` buffer, which the program fills with 0xaa first.
#[derive(Clone, Copy)]
enum ErrBuffer {
    Any = 0,
    /// A message cut to `err-len - 1` bytes (the cases pass 4) and a NUL, nothing after it.
    Truncated = 1,
    /// Untouched (the cases pass an `err-len` of 0).
    Untouched = 2,
}

/// One loader call of a [`loader_program`], as a WAT expression, and the result it must give.
struct LoaderCase {
    name: &'static str,
    call: String,
    expect: i32,
    err: ErrBuffer,
}

fn case(name: &'static str, call: String, expect: i32, err: ErrBuffer) -> LoaderCase {
    LoaderCase {
        name,
        call,
        expect,
        err,
    }
}

/// `dl_open(file, flags, no search path, caller_addr, handle, ERR, err_len)`.
fn open(file: u32, flags: i32, caller_addr: u32, handle: u32, err_len: u32) -> String {
    format!(
        "(call $open (i32.const {file}) (i32.const {flags}) (i32.const {caller_addr}) (i32.const {handle}) (i32.const {err_len}))"
    )
}

/// `dl_sym(handle, name, caller_addr, ADDR, ERR, err_len)`.
fn sym(handle: &str, name: u32, caller_addr: u32, err_len: u32) -> String {
    format!(
        "(call $sym {handle} (i32.const {name}) (i32.const {caller_addr}) (i32.const {err_len}))"
    )
}

fn close(handle: &str) -> String {
    format!("(call $dl_close {handle})")
}

/// A program that makes each loader call of `cases` in turn and exits with the number of the
/// first that did not give its expected result and error buffer, or 0. It is dynamically linked
/// if `dynamic`, and exports a function `probe` to look up.
fn loader_program(dynamic: bool, cases: &[LoaderCase]) -> Vec<u8> {
    // Imports, then definitions: wat wants imports first.
    let (imports, definitions) = if dynamic {
        (
            r#"(@custom "dylink.0" "\01\05\80\04\00\00\00")
               (import "env" "memory" (memory 2 65536 shared))
               (import "env" "__indirect_function_table" (table 3 funcref))"#,
            r#"(global (export "__stack_pointer") (mut i32) (i32.const 131072))
               (export "__indirect_function_table" (table 0))"#,
        )
    } else {
        ("", r#"(memory (export "memory") 2)"#)
    };
    let strings: String = STRINGS.iter().map(|s| format!("{s}\\00")).collect();
    let strings_len: usize = STRINGS.iter().map(|s| s.len() + 1).sum();
    let calls: String = cases
        .iter()
        .enumerate()
        .map(|(index, case)| {
            format!(
                "(call $expect (i32.const {}) {} (i32.const {}) (i32.const {}))\n",
                index + 1,
                case.call,
                case.expect,
                case.err as i32
            )
        })
        .collect();
    let (err3, err4) = (ERR + 3, ERR + 4);
    let long_end = LONG + 5000;
    wat::parse_str(format!(
        r#"(module
          {imports}
          (import "wasixv2" "dl_open"
            (func $dl_open (param i32 i32 i32 i32 i32 i32 i32) (result i32)))
          (import "wasixv2" "dl_sym" (func $dl_sym (param i32 i32 i32 i32 i32 i32) (result i32)))
          (import "wasixv2" "dl_close" (func $dl_close (param i32) (result i32)))
          (import "wasixv2" "dl_next_init" (func $dl_next_init (param i32) (result i32)))
          (import "wasixv2" "call_dynamic" (func $call (param i32 i32 i32 i32 i32 i32) (result i32)))
          (import "wasixv2" "reflect_signature" (func $reflect (param i32 i32 i32 i32 i32 i32 i32) (result i32)))
          (import "wasixv2" "closure_allocate" (func $allocate (param i32) (result i32)))
          (import "wasixv2" "closure_prepare" (func $prepare (param i32 i32 i32 i32 i32 i32 i32) (result i32)))
          (import "wasixv2" "closure_free" (func $free (param i32) (result i32)))
          (import "wasixv2" "exit_group" (func $exit (param i32)))
          {definitions}
          (data $strings "{strings}")
          (func (export "probe"))
          (func (export "backing") (param i32 i32 i32))
          (func $cacheable (result i32)
            (drop (call $reflect (i32.load (i32.const {ADDR}))
              (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)
              (i32.const 0x1e100) (i32.const 12)))
            (i32.load (i32.const 0x1e100)))
          (func $open (param $file i32) (param $flags i32) (param $caller i32) (param $handle i32)
                      (param $len i32) (result i32)
            (memory.fill (i32.const {ERR}) (i32.const 0xaa) (i32.const 16))
            (call $dl_open (local.get $file) (local.get $flags) (i32.const 0) (local.get $caller)
              (local.get $handle) (i32.const {ERR}) (local.get $len)))
          (func $sym (param $handle i32) (param $name i32) (param $caller i32) (param $len i32)
                     (result i32)
            (memory.fill (i32.const {ERR}) (i32.const 0xaa) (i32.const 16))
            (call $dl_sym (local.get $handle) (local.get $name) (local.get $caller)
              (i32.const {ADDR}) (i32.const {ERR}) (local.get $len)))
          (func $expect (param $case i32) (param $got i32) (param $want i32) (param $err i32)
            (if (i32.ne (local.get $got) (local.get $want))
              (then (call $exit (local.get $case))))
            (if (i32.eq (local.get $err) (i32.const 1))
              (then
                (if (i32.or
                      (i32.or (i32.eqz (i32.load8_u (i32.const {ERR})))
                              (i32.eq (i32.load8_u (i32.const {ERR})) (i32.const 0xaa)))
                      (i32.or (i32.ne (i32.load8_u (i32.const {err3})) (i32.const 0))
                              (i32.ne (i32.load8_u (i32.const {err4})) (i32.const 0xaa))))
                  (then (call $exit (local.get $case))))))
            (if (i32.eq (local.get $err) (i32.const 2))
              (then
                (if (i32.ne (i32.load8_u (i32.const {ERR})) (i32.const 0xaa))
                  (then (call $exit (local.get $case)))))))
          (func (export "_start")
            (memory.init $strings (i32.const {BASE}) (i32.const 0) (i32.const {strings_len}))
            (memory.fill (i32.const {LONG}) (i32.const 0x61) (i32.const 5000))
            (i32.store8 (i32.const {long_end}) (i32.const 0))
            {calls}
            (call $exit (i32.const 0))
            unreachable))"#
    ))
    .expect("valid test module")
}

/// A side module exporting `side_value`, with the `wasixv2.abi` descriptor `descriptor`.
fn side_module(descriptor: Option<&str>) -> Vec<u8> {
    let descriptor = descriptor
        .map(|bytes| format!(r#"(@custom "wasixv2.abi" "{bytes}")"#))
        .unwrap_or_default();
    wat::parse_str(format!(
        r#"(module
          (@custom "dylink.0" "\01\05\80\04\00\02\00")
          {descriptor}
          (import "env" "memory" (memory 1 65536 shared))
          (import "env" "__indirect_function_table" (table 3 funcref))
          (import "env" "__table_base" (global $base i32))
          (elem (global.get $base) $value)
          (func $value (export "side_value") (result i32) (i32.const 17)))"#
    ))
    .expect("valid side module")
}

/// A table writer whose start function marks memory if it is allowed to instantiate.
fn table_writer(active: bool) -> Vec<u8> {
    let write = if active {
        "(elem (i32.const 1) $replacement)"
    } else {
        ""
    };
    let body = if active {
        ""
    } else {
        "i32.const 1 ref.null func table.set 0"
    };
    wat::parse_str(format!(
        r#"(module
      (@custom "dylink.0" "\01\05\80\04\00\00\00")
      (import "env" "memory" (memory 1 65536 shared))
      (import "env" "__indirect_function_table" (table 3 funcref))
      (import "wasixv2" "exit_group" (func $exit (param i32)))
      (func $replacement (param f32))
      {write}
      (func (export "mutate") {body})
      (func $start (i32.store (i32.const 0x1e090) (i32.const 99)))
      (start $start))"#
    ))
    .unwrap()
}

/// Runs a [`loader_program`] of `cases` with the side modules of [`STRINGS`] in `/bin`.
async fn run_loader_cases(dynamic: bool, cases: &[LoaderCase]) {
    let zeros16 = "\\00".repeat(16);
    let commands = [
        ("main", loader_program(dynamic, cases)),
        ("good.so", side_module(None)),
        ("mutating.so", table_writer(false)),
        ("active.so", table_writer(true)),
        // Version 2, which this host does not know.
        (
            "bad-version.so",
            side_module(Some(&format!("\\18\\00\\00\\00\\02\\00\\00\\00{zeros16}"))),
        ),
        // Version 1 with an unknown required bit.
        (
            "bad-required.so",
            side_module(Some(&format!(
                "\\18\\00\\00\\00\\01\\00\\00\\00\\01{}",
                "\\00".repeat(15)
            ))),
        ),
    ];
    let local = tokio::task::LocalSet::new();
    let status = local
        .run_until(async {
            let mut machine = Machine::new();
            machine
                .install_commands(
                    commands.map(|(name, image)| (name.to_string(), OwnedBuffer::from(image))),
                )
                .await
                .unwrap();
            let config = ProcessConfig {
                args: vec!["main".into()],
                env: Vec::new(),
                stdio: Stdio {
                    stdin: Arc::new(EmptySource),
                    stdout: Arc::new(Capture::default()),
                    stderr: Arc::new(Capture::default()),
                },
            };
            let status = tokio::time::timeout(
                Duration::from_secs(60),
                machine.run_file(&Engine::default(), "/bin/main", config),
            )
            .await;
            drop(machine);
            status
        })
        .await;
    tokio::time::timeout(Duration::from_secs(10), local)
        .await
        .expect("executor cleanup drained");
    let status = status.expect("bounded loader program").unwrap();
    assert!(
        status == 0,
        "case {status} failed: {}",
        cases[status as usize - 1].name
    );
}

/// A cacheable report seals the lifetime promise before any side-module start/element runs.
#[tokio::test]
async fn reflection_seals_the_table_but_allows_safe_libraries_and_reusable_closures() {
    let mut cases = vec![
        case(
            "resolve main",
            sym(RTLD_DEFAULT, string("probe"), 0, 4),
            0,
            ErrBuffer::Any,
        ),
        case("seal", "(call $cacheable)".into(), 1, ErrBuffer::Any),
        case(
            "safe library",
            open(string("/bin/good.so"), RTLD_NOW, 0, HANDLE, 4),
            0,
            ErrBuffer::Any,
        ),
        case(
            "still stable",
            "(call $cacheable)".into(),
            1,
            ErrBuffer::Any,
        ),
        case(
            "code writer",
            open(string("/bin/mutating.so"), RTLD_NOW, 0, HANDLE, 4),
            -ENOEXEC,
            ErrBuffer::Truncated,
        ),
        case(
            "element writer",
            open(string("/bin/active.so"), RTLD_NOW, 0, HANDLE, 4),
            -ENOEXEC,
            ErrBuffer::Truncated,
        ),
        case(
            "rejected module did not start",
            "(i32.load (i32.const 0x1e090))".into(),
            0,
            ErrBuffer::Any,
        ),
        case(
            "promise survives refusal",
            "(call $cacheable)".into(),
            1,
            ErrBuffer::Any,
        ),
        case(
            "resolve backing",
            sym(RTLD_DEFAULT, string("backing"), 0, 4),
            0,
            ErrBuffer::Any,
        ),
        case(
            "save backing",
            format!(
                "(block (result i32) (i32.store (i32.const {CTORS}) (i32.load (i32.const {ADDR}))) (i32.const 0))"
            ),
            0,
            ErrBuffer::Any,
        ),
        case(
            "allocate closure",
            format!("(call $allocate (i32.const {ADDR}))"),
            0,
            ErrBuffer::Any,
        ),
    ];
    for (name, count) in [("prepare", 0), ("reprepare", 1)] {
        cases.push(case(name, format!("(call $prepare (i32.load (i32.const {CTORS})) (i32.load (i32.const {ADDR})) (i32.const 0x1e080) (i32.const {count}) (i32.const 0) (i32.const 0) (i32.const 0))"), 0, ErrBuffer::Any));
        cases.push(case(
            "closure is never stable",
            "(call $cacheable)".into(),
            0,
            ErrBuffer::Any,
        ));
    }
    cases.push(case(
        "free",
        format!("(call $free (i32.load (i32.const {ADDR})))"),
        0,
        ErrBuffer::Any,
    ));
    run_loader_cases(true, &cases).await;
}

/// No permanence was promised, so loading a writer is allowed and disables later caching.
#[tokio::test]
async fn unsealed_tables_can_admit_mutating_libraries() {
    run_loader_cases(
        true,
        &[
            case("resolve for call", sym(RTLD_DEFAULT, string("probe"), 0, 4), 0, ErrBuffer::Any),
            case("ordinary call does not seal", format!("(call $call (i32.load (i32.const {ADDR})) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0))"), 0, ErrBuffer::Any),
            case(
                "admit writer",
                open(string("/bin/mutating.so"), RTLD_NOW, 0, HANDLE, 4),
                0,
                ErrBuffer::Any,
            ),
            case("admitted module started", "(i32.load (i32.const 0x1e090))".into(), 99, ErrBuffer::Any),
            case(
                "resolve main",
                sym(RTLD_DEFAULT, string("probe"), 0, 4),
                0,
                ErrBuffer::Any,
            ),
            case("unproven", "(call $cacheable)".into(), 0, ErrBuffer::Any),
        ],
    )
    .await;
}

/// libc2 drains the initializer queue before `main` in every program that links `dlopen`,
/// and aborts if that fails. A static program loaded nothing at startup, so its queue is empty;
/// the other loader calls fail with `EOPNOTSUPP`, as there is no loader.
#[tokio::test]
async fn a_static_program_has_an_empty_initializer_queue_and_no_loader() {
    // See #177: review what dlopen should do in static programs.
    use ErrBuffer::*;
    let probe = string("probe");
    run_loader_cases(
        false,
        &[
            case(
                "dl_next_init",
                format!("(call $dl_next_init (i32.const {CTORS}))"),
                0,
                Any,
            ),
            case(
                "dl_open",
                open(0, RTLD_NOW, 0, HANDLE, 4),
                -EOPNOTSUPP,
                Truncated,
            ),
            case(
                "dl_open, err-len 0",
                open(0, RTLD_NOW, 0, HANDLE, 0),
                -EOPNOTSUPP,
                Untouched,
            ),
            case(
                "dl_sym",
                sym(RTLD_DEFAULT, probe, 0, 4),
                -EOPNOTSUPP,
                Truncated,
            ),
            case("dl_close", close(RTLD_MAIN), -EOPNOTSUPP, Any),
        ],
    )
    .await;
}

/// The `dl-*` calls of a dynamically linked program, in order: the special handles, flag and
/// length checks, the `err` buffer, reference counts of `dl-close`, and side modules whose ABI
/// descriptor the host refuses.
#[tokio::test]
async fn dynamic_loader_calls_follow_the_handle_flag_and_error_rules() {
    use ErrBuffer::*;
    let (probe, side_value, good) = (
        string("probe"),
        string("side_value"),
        string("/bin/good.so"),
    );
    let opened = format!("(i32.load (i32.const {HANDLE}))");
    run_loader_cases(
        true,
        &[
            case("RTLD_DEFAULT", sym(RTLD_DEFAULT, probe, 0, 16), 0, Any),
            case(
                "RTLD_NEXT",
                sym(RTLD_NEXT, probe, 0, 4),
                -EOPNOTSUPP,
                Truncated,
            ),
            case(
                "dl_sym caller-addr",
                sym(RTLD_DEFAULT, probe, 8, 4),
                -EOPNOTSUPP,
                Truncated,
            ),
            case(
                "unknown flag",
                open(0, RTLD_NOW | RTLD_UNKNOWN, 0, HANDLE, 4),
                -EINVAL,
                Truncated,
            ),
            case(
                "unknown flag, err-len 0",
                open(0, RTLD_NOW | RTLD_UNKNOWN, 0, HANDLE, 0),
                -EINVAL,
                Untouched,
            ),
            case(
                "dl_open caller-addr",
                open(0, RTLD_NOW, 8, HANDLE, 4),
                -EOPNOTSUPP,
                Truncated,
            ),
            case(
                "long file",
                open(LONG, RTLD_NOW, 0, HANDLE, 4),
                -ENAMETOOLONG,
                Truncated,
            ),
            case(
                "long symbol",
                sym(RTLD_DEFAULT, LONG, 0, 4),
                -ENAMETOOLONG,
                Truncated,
            ),
            case(
                "long symbol, err-len 0",
                sym(RTLD_DEFAULT, LONG, 0, 0),
                -ENAMETOOLONG,
                Untouched,
            ),
            case("close main, never opened", close(RTLD_MAIN), -EINVAL, Any),
            case(
                "RTLD_DEFAULT after that",
                sym(RTLD_DEFAULT, probe, 0, 16),
                0,
                Any,
            ),
            case("main after that", sym(RTLD_MAIN, probe, 0, 16), 0, Any),
            case("open main", open(0, RTLD_NOW, 0, HANDLE, 16), 0, Any),
            case("open main again", open(0, RTLD_NOW, 0, HANDLE, 16), 0, Any),
            case("main's handle", opened.clone(), 1, Any),
            case("first close", close(RTLD_MAIN), 0, Any),
            case("second close", close(RTLD_MAIN), 0, Any),
            case("third close", close(RTLD_MAIN), -EINVAL, Any),
            case(
                "unknown descriptor version",
                open(string("/bin/bad-version.so"), RTLD_NOW, 0, HANDLE, 4),
                -ENOEXEC,
                Truncated,
            ),
            case(
                "unknown required bit",
                open(string("/bin/bad-required.so"), RTLD_NOW, 0, HANDLE, 4),
                -ENOEXEC,
                Truncated,
            ),
            case(
                "open a side module",
                open(good, RTLD_NOW, 0, HANDLE, 16),
                0,
                Any,
            ),
            case("look it up", sym(&opened, side_value, 0, 16), 0, Any),
            case(
                "unwritable handle",
                open(good, RTLD_NOW, 0, 0xffff_fff0, 4),
                -EFAULT,
                Truncated,
            ),
            case("close it", close(&opened), 0, Any),
            case("close it again", close(&opened), -EINVAL, Any),
        ],
    )
    .await;
}
