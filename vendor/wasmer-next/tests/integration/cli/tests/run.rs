//! Basic tests for the `run` subcommand

use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
};

use assert_cmd::{assert::Assert, prelude::OutputAssertExt};
use once_cell::sync::Lazy;
use predicates::str::contains;
use rand::RngExt;
use tempfile::TempDir;
use wasmer_integration_tests_cli::{
    asset_path,
    fixtures::{self, php, resources},
    integration_webc_path, wasmer_command,
};

#[cfg(unix)]
use wasmer_integration_tests_cli::{assert_closed_stdout_exit, output_with_closed_stdout};

static RUST_LOG: Lazy<String> = Lazy::new(|| {
    if cfg!(feature = "debug") {
        "trace".to_string()
    } else {
        [
            "info",
            "wasmer_wasix::resolve=debug",
            "wasmer_wasix::runners=debug",
            "wasmer_wasix=debug",
            "virtual_fs::trace_fs=trace",
        ]
        .join(",")
    }
});

/// A version of `$RUST_LOG` used for checking cache messages.
static CACHE_RUST_LOG: Lazy<String> = Lazy::new(|| {
    [
        "wasmer_wasix::runtime::resolver::wapm_source=debug",
        "wasmer_wasix::runtime::resolver::web_source=debug",
        "wasmer_wasix::runtime::package_loader::builtin_loader=debug",
        "wasmer_wasix::runtime::module_cache::filesystem=debug",
    ]
    .join(",")
});

#[cfg(target_os = "linux")]
#[test]
fn list_cwd() {
    let package = stage_package_fixture("list-cwd");

    let output = wasmer_command()
        .arg("run")
        .arg(package.path())
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    eprintln!("{}", String::from_utf8(output.stderr).unwrap());
    assert!(output.status.success(), "wasmer run failed:\n{stdout}");

    // The command's `cwd` annotation is `/data`, where the package directory is mapped, so
    // "./" lists the staged package.
    let mut listed: Vec<_> = stdout.lines().collect();
    listed.sort_unstable();
    assert_eq!(listed, [".", "..", "main.wasm", "wasmer.toml"], "{stdout}");
}

#[cfg(target_os = "linux")]
#[test]
fn nested_mounted_paths() {
    let package = stage_package_fixture("nested-mounted-paths");
    let webc = package.path().join("out.webc");

    wasmer_command()
        .arg("-q")
        .arg("package")
        .arg("build")
        .arg(".")
        .arg("-o")
        .arg(&webc)
        .current_dir(package.path())
        .assert()
        .success();

    let host_output = wasmer_command()
        .arg("run")
        .arg(package.path())
        .output()
        .unwrap();
    let host_stdout = String::from_utf8(host_output.stdout).unwrap();

    let webc_output = wasmer_command()
        .arg("run")
        .arg(webc)
        .arg(".")
        .output()
        .unwrap();

    let webc_stdout = String::from_utf8(webc_output.stdout).unwrap();

    // Each directory's entries, sorted, since a directory lists in no particular order.
    let listings = |stdout: &str| -> Vec<(String, Vec<String>)> {
        stdout
            .split("\n\n")
            .map(|section| {
                let mut lines = section.lines();
                let dir = lines.next().unwrap_or_default().to_string();
                let mut entries: Vec<String> = lines.map(str::to_string).collect();
                entries.sort_unstable();
                (dir, entries)
            })
            .collect()
    };
    let entries = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
    for stdout in [&host_stdout, &webc_stdout] {
        let listed = listings(stdout);
        assert_eq!(listed.len(), 4, "{stdout}");
        // The root holds the machine's own directories too; only the mounts matter here.
        assert_eq!(listed[0].0, "/:");
        assert!(listed[0].1.contains(&"app".to_string()), "{stdout}");
        assert_eq!(listed[1], ("/app:".into(), entries(&[".", "..", "a", "b"])));
        assert_eq!(
            listed[2],
            ("/app/a:".into(), entries(&[".", "..", "data-a.txt"]))
        );
        assert_eq!(
            listed[3],
            ("/app/b:".into(), entries(&[".", "..", "data-b.txt"]))
        );
    }
}

// The test would be very slow on Windows or macOS
#[cfg_attr(any(target_os = "macos", target_os = "windows"), ignore)]
#[test]
fn run_python_create_temp_dir_in_subprocess() {
    let resources = resources().join("python").join("temp-dir-in-child");

    let output = wasmer_command()
        .arg("run")
        .arg("python/python")
        .arg("--cranelift")
        .arg("--volume")
        .arg(format!("{}:/code", resources.display()))
        .arg("--")
        .arg("/code/main.py")
        .output()
        .unwrap();

    assert_eq!(output.stdout, "0".as_bytes().to_vec());
}

#[test]
fn run_php_with_sqlite() {
    let (php_wasm, app_dir) = php();
    // SQLite3 opens read-write and creates the database, so an empty directory is enough.
    let db = TempDir::new().unwrap();

    let output = wasmer_command()
        .arg("-q")
        .arg("run")
        .arg(php_wasm)
        .arg("--volume")
        .arg(format!("{}:/db", db.path().display()))
        .arg("--volume")
        .arg(format!("{}:/app", app_dir.display()))
        .arg("--")
        .arg("/app/test.php")
        .output()
        .unwrap();

    assert_eq!(output.stdout, "0".as_bytes().to_vec());
}

#[test]
fn run_wasi_works() {
    let assert = wasmer_command()
        .arg("run")
        .arg(fixtures::qjs())
        .arg("--")
        .arg("-e")
        .arg("print(3 * (4 + 5))")
        .assert()
        .success();

    assert.stdout("27\n");
}

/// See <https://github.com/wasmerio/wasmer/issues/6835>. Needs a WASI module:
/// `fixtures::fib()` imports nothing, so it never reaches the WASI runner.
#[cfg(unix)]
#[test]
fn issue_6835_run_wasi_forwards_non_utf8_host_env() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};

    let assert = wasmer_command()
        .arg("run")
        .arg("--forward-host-env")
        .arg(fixtures::qjs())
        .arg("--")
        .arg("-e")
        .arg("print(3 * (4 + 5))")
        .env("WASMER_TEST_NON_UTF8", OsStr::from_bytes(b"V\xffW"))
        .assert()
        .success();

    assert.stdout("27\n");
}

// The test would be very slow on Windows and macOS
#[cfg_attr(any(target_os = "windows", target_os = "macos"), ignore)]
#[test]
fn test_wasmer_run_pirita_works() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let python_wasmer_path = temp_dir.path().join("python.wasmer");
    std::fs::copy(fixtures::python(), &python_wasmer_path).unwrap();

    let output = wasmer_command()
        .arg("run")
        .arg(python_wasmer_path)
        .arg("--")
        .arg("-c")
        .arg("print(\"hello\")")
        .output()
        .unwrap();

    output.assert().success().stdout("hello\n");
}

// The test would be very slow on Windows or macOS
#[cfg_attr(any(target_os = "macos", target_os = "windows"), ignore)]
#[test]
fn test_wasmer_run_pirita_url_works() {
    let assert = wasmer_command()
        .arg("run")
        .arg("python/python")
        .arg("--cranelift")
        .arg("--")
        .arg("-c")
        .arg("print(\"hello\")")
        .assert()
        .success();

    assert.stdout("hello\n");
}

#[test]
fn test_wasmer_run_works_with_dir() {
    let temp_dir = tempfile::TempDir::new().unwrap();
    let qjs_path = temp_dir.path().join("qjs.wasm");

    std::fs::copy(fixtures::qjs(), qjs_path).unwrap();
    std::fs::copy(
        fixtures::qjs_wasmer_toml(),
        temp_dir.path().join("wasmer.toml"),
    )
    .unwrap();

    assert!(temp_dir.path().exists());
    assert!(temp_dir.path().join("wasmer.toml").exists());
    assert!(temp_dir.path().join("qjs.wasm").exists());

    // test with "wasmer qjs.wasm"
    wasmer_command()
        .arg(temp_dir.path())
        .arg("--")
        .arg("--quit")
        .assert()
        .success();

    // test again with "wasmer run qjs.wasm"
    wasmer_command()
        .arg("run")
        .arg(temp_dir.path())
        .arg("--")
        .arg("--quit")
        .assert()
        .success();
}

#[test]
// The test would be very slow on Windows and macOS
#[cfg_attr(any(target_os = "windows", target_os = "macos"), ignore)]
fn test_wasmer_run_works() {
    let assert = wasmer_command()
        .arg(PYTHON_PACKAGE_WITH_VERSION)
        .arg(format!("--volume={}:.", asset_path().display()))
        .arg("test.py")
        .assert()
        .success();

    assert.stdout("hello\n");

    // same test again, but this time with "wasmer run ..."
    let assert = wasmer_command()
        .arg("run")
        .arg(PYTHON_PACKAGE_WITH_VERSION)
        .arg(format!("--volume={}:.", asset_path().display()))
        .arg("test.py")
        .assert()
        .success();

    assert.stdout("hello\n");

    // same test again, but this time without specifying the registry in the URL
    let assert = wasmer_command()
        .arg("run")
        .arg(PYTHON_PACKAGE_WITH_VERSION)
        .arg(format!("--volume={}:.", asset_path().display()))
        .arg("--registry=wasmer.io")
        .arg("test.py")
        .assert()
        .success();

    assert.stdout("hello\n");
}

#[test]
fn run_no_imports_wasm_works() {
    wasmer_command()
        .arg("run")
        .arg(fixtures::fib())
        .assert()
        .success();
}

#[test]
fn run_wasi_works_non_existent() -> anyhow::Result<()> {
    let assert = wasmer_command()
        .arg("run")
        .arg("does-not/exist")
        .assert()
        .failure();

    assert
        .stderr(contains(
            "Unable to find \"does-not/exist\" in the registry",
        ))
        .stderr(contains("1: failed to query package"));

    Ok(())
}

/// Writes `main.wasm`, a dynamically linked program that exits with what `dlopen` of
/// `/lib/side.so` returns, and that `side.so`, into `directory`. Returns the program's path.
fn dynamic_main_with_side_module(directory: &std::path::Path) -> std::path::PathBuf {
    let main = directory.join("main.wasm");
    let side = directory.join("side.so");
    std::fs::write(
        &main,
        wat::parse_str(
            r#"(module
                (@custom "dylink.0" "\01\05\80\04\00\00\00")
                (import "env" "memory" (memory 1 65536 shared))
                (import "env" "__indirect_function_table" (table 3 funcref))
                (import "env" "__memory_base" (global $base i32))
                (import "wasixv2" "dl_open" (func $open (param i32 i32 i32 i32 i32 i32 i32) (result i32)))
                (import "wasixv2" "exit_group" (func $exit (param i32)))
                (global (export "__stack_pointer") (mut i32) (i32.const 131072))
                (export "__indirect_function_table" (table 0))
                ;; A dynamically linked module's data is passive: its own code copies it.
                (data $path "/lib/side.so\00")
                (func (export "_start")
                    (memory.init $path (global.get $base) (i32.const 0) (i32.const 13))
                    (call $exit
                        (call $open
                            (global.get $base)
                            (i32.const 2) ;; RTLD_NOW
                            (i32.add (global.get $base) (i32.const 16))
                            (i32.const 0)
                            (i32.add (global.get $base) (i32.const 24))
                            (i32.add (global.get $base) (i32.const 32))
                            (i32.const 100)))))"#,
        )
        .unwrap(),
    )
    .unwrap();
    std::fs::write(
        &side,
        wat::parse_str(
            r#"(module
                (@custom "dylink.0" "\01\05\80\04\00\00\00")
                (import "env" "memory" (memory 1 65536 shared))
                (func (export "side_value") (result i32) i32.const 17))"#,
        )
        .unwrap(),
    )
    .unwrap();
    main
}

#[cfg(unix)]
#[test]
fn run_side_module_hits_disk_cache_on_second_run() {
    let files = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let main = dynamic_main_with_side_module(files.path());

    let run = || {
        wasmer_command()
            .arg("run")
            .arg(format!("--volume={}:/lib", files.path().display()))
            .arg(&main)
            .env("WASMER_CACHE_DIR", cache.path())
            .env(
                "RUST_LOG",
                "wasmer_wasix::runtime::module_cache::filesystem=debug",
            )
            .assert()
            .success()
    };
    // One cache entry each for the executable and the library.
    run().stderr(contains("Saved to disk").count(2));
    run()
        .stderr(contains("Cache hit!").count(2))
        .stderr(contains("Saved to disk").count(0));
}

/// A dynamically linked program starts from its compiled artifact alone: the loader reads
/// what it links against from the compiled module.
#[cfg(unix)]
#[test]
#[cfg_attr(
    feature = "v8",
    ignore = "wasmer may not have the 'compile' command with this backend"
)]
fn run_precompiled_dynamic_main_loads_its_side_module() {
    let files = TempDir::new().unwrap();
    let main = dynamic_main_with_side_module(files.path());
    let artifact = files.path().join("main.wasmu");
    wasmer_command()
        .arg("compile")
        .arg(&main)
        .arg("-o")
        .arg(&artifact)
        .assert()
        .success();
    std::fs::remove_file(&main).unwrap();
    wasmer_command()
        .arg("run")
        .arg(format!("--volume={}:/lib", files.path().display()))
        .arg(&artifact)
        .assert()
        .success();
}

const PYTHON_PACKAGE_WITH_VERSION: &str = "python/python@3.13.5";

// The test would be very slow on Windows or macOS
#[cfg_attr(any(target_os = "macos", target_os = "windows"), ignore)]
#[test]
fn run_test_caching_works_for_packages() {
    // we're testing the cache, so we don't want to reuse the current user's
    // $WASMER_DIR
    let wasmer_dir = TempDir::new().unwrap();

    let assert = wasmer_command()
        .arg("python/python")
        .arg("--cranelift")
        .arg(format!("--volume={}:/app", asset_path().display()))
        .arg("--registry=wasmer.io")
        .arg("/app/test.py")
        .env("WASMER_CACHE_DIR", wasmer_dir.path())
        .env("RUST_LOG", "debug")
        .assert();

    assert
        .success()
        .stderr(contains("backend_source: Querying the GraphQL API"))
        .stderr(contains("webc_package_download_start"))
        .stderr(contains("builtin_loader: Saved to disk"));

    let assert = wasmer_command()
        .arg("python/python")
        .arg("--cranelift")
        .arg(format!("--volume={}:/app", asset_path().display()))
        .arg("--registry=wasmer.io")
        .arg("/app/test.py")
        .env("WASMER_CACHE_DIR", wasmer_dir.path())
        .env("RUST_LOG", "debug")
        .assert()
        .success();

    assert
        .stderr(contains("backend_source: Cache hit!"))
        .stderr(contains("builtin_loader: Cache hit!"))
        .stderr(contains("module_cache::filesystem: Cache hit!"));
}

// The test would be very slow on Windows or macOS
#[cfg_attr(any(target_os = "macos", target_os = "windows"), ignore)]
#[test]
fn run_test_caching_works_for_packages_with_versions() {
    let wasmer_dir = TempDir::new().unwrap();

    let assert = wasmer_command()
        .arg(PYTHON_PACKAGE_WITH_VERSION)
        .arg(format!("--volume={}:/app", asset_path().display()))
        .arg("--registry=wasmer.io")
        .arg("--cranelift")
        .arg("/app/test.py")
        .env("RUST_LOG", "debug")
        .env("WASMER_CACHE_DIR", wasmer_dir.path())
        .assert()
        .success();

    assert
        .success()
        .stderr(contains("backend_source: Querying the GraphQL API"))
        .stderr(contains("webc_package_download_start"))
        .stderr(contains("builtin_loader: Saved to disk"));

    let assert = wasmer_command()
        .arg(PYTHON_PACKAGE_WITH_VERSION)
        .arg(format!("--volume={}:/app", asset_path().display()))
        .arg("--registry=wasmer.io")
        .arg("--cranelift")
        .arg("/app/test.py")
        .env("RUST_LOG", "debug")
        .env("WASMER_CACHE_DIR", wasmer_dir.path())
        .assert();

    assert
        .stderr(contains("backend_source: Cache hit!"))
        .stderr(contains("builtin_loader: Cache hit!"))
        .stderr(contains("module_cache::filesystem: Cache hit!"));
}

// The test would be very slow on Windows or macOS
#[cfg_attr(any(target_os = "macos", target_os = "windows"), ignore)]
#[test]
fn run_test_caching_works_for_urls() {
    let wasmer_dir = TempDir::new().unwrap();

    let assert = wasmer_command()
        .arg("run")
        .arg(format!("https://wasmer.io/{PYTHON_PACKAGE_WITH_VERSION}"))
        .arg(format!("--volume={}:/app", asset_path().display()))
        .arg("--cranelift")
        .arg("/app/test.py")
        .env("RUST_LOG", &*CACHE_RUST_LOG)
        .env("WASMER_CACHE_DIR", wasmer_dir.path())
        .assert()
        .success();

    assert
        .success()
        .stderr(contains("webc_package_download_start"))
        .stderr(contains("builtin_loader: Saved to disk"));

    let assert = wasmer_command()
        .arg("run")
        .arg(format!("https://wasmer.io/{PYTHON_PACKAGE_WITH_VERSION}"))
        .arg(format!("--volume={}:/app", asset_path().display()))
        .arg("--cranelift")
        .arg("/app/test.py")
        .env("RUST_LOG", &*CACHE_RUST_LOG)
        .env("WASMER_CACHE_DIR", wasmer_dir.path())
        .assert()
        .success();

    assert
        // Got a cache hit downloading the *.webc file's metadata
        .stderr(contains("web_source: Cache hit"))
        // Cache hit downloading the *.webc file (it's identified based on sha256 hash - not the package name)
        .stderr(contains("builtin_loader: Cache hit!"))
        // Cache hit compiling the module
        .stderr(contains("module_cache::filesystem: Cache hit!"));
}

// This test verifies that "wasmer run --invoke _start module.wat"
// works the same as "wasmer run module.wat" (without --invoke).
#[test]
fn run_invoke_works_with_nomain_wasi() {
    // In this example the function "wasi_unstable.arg_sizes_get"
    // is a function that is imported from the WASI env.
    let wasi_wat = "
    (module
        (import \"wasi_unstable\" \"args_sizes_get\"
          (func $__wasi_args_sizes_get (param i32 i32) (result i32)))
        (func $_start)
        (memory 1)
        (export \"memory\" (memory 0))
        (export \"_start\" (func $_start))
      )
    ";

    let random = rand::random::<u64>();
    let module_file = std::env::temp_dir().join(format!("{random}.wat"));
    std::fs::write(&module_file, wasi_wat.as_bytes()).unwrap();

    wasmer_command()
        .arg("run")
        .arg(&module_file)
        .assert()
        .success();

    wasmer_command()
        .arg("run")
        .arg("--invoke")
        .arg("_start")
        .arg(&module_file)
        .assert()
        .success();

    std::fs::remove_file(&module_file).unwrap();
}

#[test]
fn run_no_start_wasm_report_error() {
    let assert = wasmer_command()
        .arg("run")
        .arg(fixtures::wat_no_start())
        .assert()
        .failure();

    assert.stderr(contains("The module doesn't export a \"_start\" function"));
}

/// See <https://github.com/wasmerio/wasmer/issues/6279>.
#[cfg(unix)]
#[test]
fn run_invoke_exits_141_when_stdout_reader_is_closed() {
    let temp = TempDir::new().unwrap();
    let module = temp.path().join("answer.wat");
    std::fs::write(
        &module,
        r#"(module (func (export "answer") (result i32) i32.const 42))"#,
    )
    .unwrap();

    let mut cmd = wasmer_command();
    cmd.args(["run", "--invoke", "answer"]).arg(&module);
    cmd.assert().success().stdout("42\n");
    assert_closed_stdout_exit(&output_with_closed_stdout(&mut cmd), 128 + libc::SIGPIPE);
}

#[test]
fn run_invoke_reports_unsupported_funcref_result() {
    let wat = r#"
        (module
            (table 1 funcref)
            (func $target)
            (elem (i32.const 0) func $target)
            (func (export "return_funcref") (result funcref)
                (table.get (i32.const 0))))
    "#;
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("funcref-result.wat");
    std::fs::write(&module_file, wat).unwrap();

    wasmer_command()
        .arg("run")
        .arg(&module_file)
        .arg("--invoke")
        .arg("return_funcref")
        .assert()
        .failure()
        .stderr(contains(
            "Function result type FuncRef is not supported by --invoke",
        ));
}

#[cfg(feature = "v8")]
#[test]
fn run_v8_wasi_proc_exit_zero_is_success() {
    let wasi_wat = "
    (module
        (import \"wasi_snapshot_preview1\" \"proc_exit\"
          (func $__wasi_proc_exit (param i32)))
        (func $_start
          i32.const 0
          call $__wasi_proc_exit)
        (memory 1)
        (export \"memory\" (memory 0))
        (export \"_start\" (func $_start))
      )
    ";

    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("proc_exit_zero.wat");
    std::fs::write(&module_file, wasi_wat.as_bytes()).unwrap();

    wasmer_command()
        .arg("run")
        .arg("--v8")
        .arg(&module_file)
        .assert()
        .success();
}

const WASIXV2_HELLO_WAT: &str = r#"
    (module
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit_group (param i32)))
      (memory (export "memory") 1)
      (data (i32.const 16) "hello")
      (func (export "_start")
        (drop (call $write (i32.const 1) (i32.const 16) (i32.const 5)))
        (call $exit_group (i32.const 7))
        unreachable))
"#;

#[test]
fn run_wasixv2_module_forwards_stdout_and_exit_status() {
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("hello.wat");
    std::fs::write(&module_file, WASIXV2_HELLO_WAT).unwrap();

    wasmer_command()
        .arg("run")
        .arg(&module_file)
        .assert()
        .code(7)
        .stdout("hello");
}

#[test]
fn run_wasixv2_module_rejects_unsupported_options() {
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("hello.wat");
    std::fs::write(&module_file, WASIXV2_HELLO_WAT).unwrap();

    wasmer_command()
        .arg("run")
        .arg("--net=ipv4:allow=127.0.0.1:80/in")
        .arg("--invoke")
        .arg("main")
        .arg(&module_file)
        .assert()
        .failure()
        .stdout("")
        .stderr(contains(
            "the WASIX v2 kernel does not support --invoke yet",
        ));
}

/// Plain `--net` changes nothing on the WASIX v2 kernel, whose guests always reach the host's
/// network, so it is accepted (`binfmt_misc` registrations pass it), as is `--invoke _start`.
#[test]
fn run_wasixv2_module_accepts_plain_net_and_invoking_start() {
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("hello.wat");
    std::fs::write(&module_file, WASIXV2_HELLO_WAT).unwrap();

    wasmer_command()
        .arg("run")
        .arg("--net")
        .arg("--invoke=_start")
        .arg(&module_file)
        .assert()
        .code(7)
        .stdout("hello");
}

/// A module that connects over TCP to `port` of the gateway (10.0.2.2), which is the host's
/// loopback. Exits with 0, or with the errno of the call that failed.
fn wasixv2_connect_to_host_wat(port: u16) -> String {
    let [high, low] = port.to_be_bytes();
    format!(
        r#"
    (module
      (import "wasixv2" "socket" (func $socket (param i32 i32 i32) (result i32)))
      (import "wasixv2" "connect" (func $connect (param i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit_group (param i32)))
      (memory (export "memory") 1)
      ;; sockaddr_in for 10.0.2.2:{port}
      (data (i32.const 16) "\02\00\{high:02x}\{low:02x}\0a\00\02\02\00\00\00\00\00\00\00\00")
      (func $check (param $ret i32) (result i32)
        (if (i32.lt_s (local.get $ret) (i32.const 0))
          (then (call $exit_group (i32.sub (i32.const 0) (local.get $ret))) unreachable))
        (local.get $ret))
      (func (export "_start")
        (drop (call $check
          (call $connect
            (call $check (call $socket (i32.const 2) (i32.const 1) (i32.const 0)))
            (i32.const 16) (i32.const 16))))
        (call $exit_group (i32.const 0))
        unreachable))
"#
    )
}

/// `--net-allow`, `--net-deny` and the outbound rules of `--net=<rules>` decide what a
/// program reaches of the host's network. A refused connection fails with EPERM (1).
#[test]
fn run_wasixv2_net_allow_and_deny_decide_outbound_connections() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("connect.wat");
    std::fs::write(&module_file, wasixv2_connect_to_host_wat(port)).unwrap();
    let run = |flags: &[&str]| {
        wasmer_command()
            .arg("run")
            .args(flags)
            .arg(&module_file)
            .assert()
    };
    let here = format!("127.0.0.1:{port}");

    run(&[]).code(0);
    run(&["--net-allow", &here]).code(0);
    run(&["--net-allow", "192.0.2.0/24,example.org:443"]).code(1);
    run(&["--net-deny", "loopback"]).code(1);
    // `deny` is checked first.
    run(&["--net-allow", &here, "--net-deny", "tcp://127.0.0.0/8"]).code(1);
    run(&["--net-allow", &here, "--net-deny", "udp://127.0.0.0/8"]).code(0);
    // `--net=<rules>` becomes patterns of the same policy.
    run(&[&format!("--net=ipv4:allow={here}")]).code(0);
    run(&["--net=ipv4:allow=192.0.2.1:80"]).code(1);
    run(&[
        &format!("--net=ipv4:allow={here}"),
        "--net-deny",
        "loopback",
    ])
    .code(1);

    run(&["--net-allow", "example.org:http"])
        .failure()
        .stderr(contains("invalid --net, --net-allow or --net-deny pattern"))
        .stderr(contains("`example.org:http` is not a pattern"));
}

/// A module that asks the machine's DNS server (10.0.2.3) for `mirror.test`, connects to
/// the address it is answered with on port 80, sends a `GET` and copies the response to
/// its output. Exits with 0, with the DNS answer's code when that is not 0, or with the
/// errno of the call that failed.
const WASIXV2_HTTP_GET_WAT: &str = r#"
    (module
      (import "wasixv2" "socket" (func $socket (param i32 i32 i32) (result i32)))
      (import "wasixv2" "connect" (func $connect (param i32 i32 i32) (result i32)))
      (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "sendto" (func $sendto (param i32 i32 i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "recvfrom" (func $recvfrom (param i32 i32 i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit_group (param i32)))
      (memory (export "memory") 1)
      ;; sockaddr_in for 10.0.2.3:53
      (data (i32.const 16) "\02\00\00\35\0a\00\02\03\00\00\00\00\00\00\00\00")
      ;; An A query for mirror.test: 29 bytes.
      (data (i32.const 64) "\12\34\01\00\00\01\00\00\00\00\00\00\06mirror\04test\00\00\01\00\01")
      ;; sockaddr_in for port 80 of the address the answer gives.
      (data (i32.const 1100) "\02\00\00\50")
      ;; The request: 72 bytes.
      (data (i32.const 2048) "GET /dists/stable?x=1 HTTP/1.1\0d\0aHost: mirror.test\0d\0aConnection: close\0d\0a\0d\0a")
      (func $check (param $ret i32) (result i32)
        (if (i32.lt_s (local.get $ret) (i32.const 0))
          (then (call $exit_group (i32.sub (i32.const 0) (local.get $ret))) unreachable))
        (local.get $ret))
      (func (export "_start")
        (local $udp i32)
        (local $tcp i32)
        (local $answer i32)
        (local $count i32)
        (local.set $udp (call $check (call $socket (i32.const 2) (i32.const 2) (i32.const 0))))
        (drop (call $check
          (call $sendto (local.get $udp) (i32.const 64) (i32.const 29)
            (i32.const 0) (i32.const 16) (i32.const 16))))
        (i32.store (i32.const 1024) (i32.const 16))
        (local.set $answer
          (call $check
            (call $recvfrom (local.get $udp) (i32.const 512) (i32.const 512)
              (i32.const 0) (i32.const 1032) (i32.const 1024))))
        (if (i32.and (i32.load8_u (i32.const 515)) (i32.const 15))
          (then
            (call $exit_group (i32.and (i32.load8_u (i32.const 515)) (i32.const 15)))
            unreachable))
        ;; One A record ends the answer: its last four bytes are the address.
        (i32.store (i32.const 1104) (i32.load (i32.add (i32.const 508) (local.get $answer))))
        (local.set $tcp (call $check (call $socket (i32.const 2) (i32.const 1) (i32.const 0))))
        (drop (call $check (call $connect (local.get $tcp) (i32.const 1100) (i32.const 16))))
        (drop (call $check (call $write (local.get $tcp) (i32.const 2048) (i32.const 72))))
        (block $done
          (loop $more
            (local.set $count
              (call $check (call $read (local.get $tcp) (i32.const 4096) (i32.const 4096))))
            (br_if $done (i32.eqz (local.get $count)))
            (drop (call $check (call $write (i32.const 1) (i32.const 4096) (local.get $count))))
            (br $more)))
        (call $exit_group (i32.const 0))
        unreachable))
"#;

/// `--net-route` answers `http://HOST` by sending the program's requests on to a URL, from
/// the host and outside `--net-allow`.
#[test]
fn run_wasixv2_net_route_sends_requests_on_from_the_host() {
    use std::io::{Read, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mirror = server.local_addr().unwrap();
    // Answers each request with its request line.
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut stream = stream.unwrap();
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
                head.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&head);
            let line = head.lines().next().unwrap_or_default();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{line}",
                line.len()
            );
        }
    });
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("get.wat");
    std::fs::write(&module_file, WASIXV2_HTTP_GET_WAT).unwrap();
    let run = |flags: &[&str]| {
        wasmer_command()
            .arg("run")
            .args(flags)
            .arg(&module_file)
            .assert()
    };
    let route = format!("mirror.test=http://{mirror}/debian");

    // The allow list admits nothing, and the route still answers.
    run(&["--net-route", &route, "--net-allow", "nothing.test"])
        .code(0)
        .stdout(contains("HTTP/1.1 200 OK\r\n"))
        .stdout(contains("\r\n\r\nGET /debian/dists/stable?x=1 HTTP/1.1"));
    // Without the route the name is refused by the allow list (REFUSED is 5).
    run(&["--net-allow", "nothing.test"]).code(5);

    run(&["--net-route", "mirror.test"])
        .failure()
        .stderr(contains(
            "invalid --net-route `mirror.test`: it is `HOST=URL`",
        ));
    run(&["--net-route", "mirror.test=ftp://files.example"])
        .failure()
        .stderr(contains(
            "`ftp://files.example` is not a URL to route `mirror.test` to",
        ));
    run(&["--net-route", &route, "--dns=none"])
        .failure()
        .stderr(contains("--net-route answers for a name"));
}

/// Writes `hello` with `fd_write` and exits with 7 through `proc_exit`.
const WASIX1_HELLO_WAT: &str = r#"
    (module
      (import "wasi_snapshot_preview1" "fd_write"
        (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "proc_exit" (func $proc_exit (param i32)))
      (memory (export "memory") 1)
      ;; One iovec at 0: "hello" at 16.
      (data (i32.const 0) "\10\00\00\00\05\00\00\00")
      (data (i32.const 16) "hello")
      (func (export "_start")
        (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 8)))
        (call $proc_exit (i32.const 7))))
"#;

/// A WASI preview1 module runs on the WASIX v2 kernel through its v1 compatibility ABI.
#[test]
fn run_wasix1_module_forwards_stdout_and_exit_status() {
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("hello.wat");
    std::fs::write(&module_file, WASIX1_HELLO_WAT).unwrap();

    wasmer_command()
        .arg("run")
        .arg(&module_file)
        .assert()
        .code(7)
        .stdout("hello");
}

/// See <https://github.com/wasmerio/wasmer/issues/6279>.
#[cfg(unix)]
#[test]
fn run_wasix_guest_gets_sigpipe_when_stdout_reader_is_closed() {
    let temp = TempDir::new().unwrap();
    let v1 = temp.path().join("v1.wat");
    let v2 = temp.path().join("v2.wat");
    std::fs::write(&v1, WASIX1_HELLO_WAT).unwrap();
    std::fs::write(&v2, WASIXV2_HELLO_WAT).unwrap();

    for module in [&v1, &v2] {
        let output =
            output_with_closed_stdout(wasmer_command().args(["run", "--no-tty"]).arg(module));
        assert_closed_stdout_exit(&output, 128 + libc::SIGPIPE);
    }
    let output = output_with_closed_stdout(wasmer_command().arg(&v2));
    assert_closed_stdout_exit(&output, 128 + libc::SIGPIPE);
}

#[test]
fn run_wasix1_wasm64_module_is_rejected() {
    let wat = r#"
        (module
          (import "wasix_64v1" "proc_exit" (func $proc_exit (param i32)))
          (memory (export "memory") i64 1)
          (func (export "_start") (call $proc_exit (i32.const 0))))
    "#;
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("wasm64.wat");
    std::fs::write(&module_file, wat).unwrap();

    wasmer_command()
        .arg("run")
        .arg(&module_file)
        .assert()
        .failure()
        .stderr(contains("wasm64 WASIX v1 modules are not supported"));
}

/// Prints `/data/msg.txt`, then creates `/data/new.txt`. Exits with 0, or the errno of the
/// first call that failed.
const WASIXV2_PACKAGE_WAT: &str = r#"
    (module
      (import "wasixv2" "openat" (func $openat (param i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit_group (param i32)))
      (memory (export "memory") 1)
      (data (i32.const 16) "/data/msg.txt\00")
      (data (i32.const 48) "/data/new.txt\00")
      (func $check (param $ret i32) (result i32)
        (if (i32.lt_s (local.get $ret) (i32.const 0))
          (then (call $exit_group (i32.sub (i32.const 0) (local.get $ret))) unreachable))
        (local.get $ret))
      (func (export "_start")
        (local $fd i32)
        (local.set $fd (call $check
          (call $openat (i32.const -100) (i32.const 16) (i32.const 0) (i32.const 0))))
        (drop (call $write (i32.const 1) (i32.const 1024)
          (call $check (call $read (local.get $fd) (i32.const 1024) (i32.const 512)))))
        ;; O_WRONLY | O_CREAT, 0644: package volumes are writable, as on v1.
        (drop (call $check
          (call $openat (i32.const -100) (i32.const 48) (i32.const 0x41) (i32.const 420))))
        (call $exit_group (i32.const 0))
        unreachable))
"#;

/// A package directory whose command runs a WASIX v2 module, with `data/` mounted at `/data`.
fn wasixv2_package_dir() -> TempDir {
    let temp = TempDir::new().unwrap();
    let wasm = wat::parse_str(WASIXV2_PACKAGE_WAT).unwrap();
    std::fs::write(temp.path().join("main.wasm"), wasm).unwrap();
    std::fs::create_dir(temp.path().join("data")).unwrap();
    std::fs::write(temp.path().join("data/msg.txt"), "from the package\n").unwrap();
    std::fs::write(
        temp.path().join("wasmer.toml"),
        r#"
            [[module]]
            name = "main"
            source = "main.wasm"

            [fs]
            "/data" = "data"

            [[command]]
            name = "main"
            module = "main"
            runner = "wasi"
        "#,
    )
    .unwrap();
    temp
}

#[test]
fn run_wasixv2_webc_mounts_package_volumes() {
    let package = wasixv2_package_dir();
    let out = TempDir::new().unwrap();
    let webc = out.path().join("wasixv2.webc");
    wasmer_command()
        .arg("-q")
        .arg("package")
        .arg("build")
        .arg(package.path())
        .arg("-o")
        .arg(&webc)
        .assert()
        .success();
    // The package's files are only in the webc from here on.
    drop(package);

    wasmer_command()
        .arg("run")
        .arg(&webc)
        .assert()
        .success()
        .stdout("from the package\n");
}

/// A webc v2 file runs as it is: its `fs` table mounts a subtree of its "atom" volume.
#[test]
fn run_webc_v2_file_mounts_package_volumes() {
    let package = wasixv2_package_dir();
    let out = TempDir::new().unwrap();
    let v3 = out.path().join("v3.webc");
    wasmer_command()
        .arg("-q")
        .arg("package")
        .arg("build")
        .arg(package.path())
        .arg("-o")
        .arg(&v3)
        .assert()
        .success();
    drop(package);
    let v2 = out.path().join("v2.webc");
    let migrated = webc::migration::v3_to_v2(std::fs::read(&v3).unwrap()).unwrap();
    std::fs::write(&v2, migrated).unwrap();

    wasmer_command()
        .arg("run")
        .arg(&v2)
        .assert()
        .success()
        .stdout("from the package\n");
}

#[test]
fn run_wasixv2_package_dir_maps_its_fs_table() {
    let package = wasixv2_package_dir();

    wasmer_command()
        .arg("run")
        .arg(package.path())
        .assert()
        .success()
        .stdout("from the package\n");
    assert!(package.path().join("data/new.txt").exists());
}

/// Prints its arguments separated by spaces and ended by a newline, then `{suffix}`.
const WASIXV2_ECHO_WAT: &str = r#"
    (module
      (import "wasixv2" "startup_size" (func $startup_size (result i32)))
      (import "wasixv2" "startup_get" (func $startup_get (param i32 i32) (result i32)))
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit_group (param i32)))
      (memory (export "memory") 1)
      (data (i32.const 0) " \n")
      (data (i32.const 16) "{suffix}")
      (func $strlen (param $p i32) (result i32) (local $n i32)
        (block $done (loop $next
          (br_if $done (i32.eqz (i32.load8_u (i32.add (local.get $p) (local.get $n)))))
          (local.set $n (i32.add (local.get $n) (i32.const 1)))
          (br $next)))
        (local.get $n))
      (func (export "_start") (local $argc i32) (local $i i32) (local $arg i32)
        (drop (call $startup_get (i32.const 1024) (call $startup_size)))
        (local.set $argc (i32.load (i32.const 1024)))
        (block $done (loop $next
          (br_if $done (i32.ge_u (local.get $i) (local.get $argc)))
          (if (local.get $i) (then (drop (call $write (i32.const 1) (i32.const 0) (i32.const 1)))))
          (local.set $arg (i32.load (i32.add (i32.const 1028) (i32.shl (local.get $i) (i32.const 2)))))
          (drop (call $write (i32.const 1) (local.get $arg) (call $strlen (local.get $arg))))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br $next)))
        (drop (call $write (i32.const 1) (i32.const 1) (i32.const 1)))
        (drop (call $write (i32.const 1) (i32.const 16) (call $strlen (i32.const 16))))
        (call $exit_group (i32.const 0))
        unreachable))
"#;

/// `execve(argv[1], &argv[1], NULL)`; exits with the errno when that fails.
const WASIXV2_EXEC_WAT: &str = r#"
    (module
      (import "wasixv2" "startup_size" (func $startup_size (result i32)))
      (import "wasixv2" "startup_get" (func $startup_get (param i32 i32) (result i32)))
      (import "wasixv2" "execve" (func $execve (param i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit_group (param i32)))
      (memory (export "memory") 1)
      (func (export "_start")
        (drop (call $startup_get (i32.const 1024) (call $startup_size)))
        (call $exit_group (i32.sub (i32.const 0)
          (call $execve (i32.load (i32.const 1032)) (i32.const 1032) (i32.const 0))))
        unreachable))
"#;

/// Writes a guest executable, setting POSIX executable bits on Unix hosts.
fn write_executable(path: &Path, contents: impl AsRef<[u8]>) {
    std::fs::write(path, contents).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn wasixv2_echo(suffix: &str) -> Vec<u8> {
    wat::parse_str(WASIXV2_ECHO_WAT.replace("{suffix}", suffix)).unwrap()
}

fn mixed_wasi_module() -> Vec<u8> {
    wat::parse_str(
        r#"(module
          (import "wasi_unstable" "sched_yield" (func $yield (result i32)))
          (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
          (memory (export "memory") 1)
          (func (export "_start")
            (call $exit (call $yield))))"#,
    )
    .unwrap()
}

#[test]
fn run_deny_multiple_wasi_versions_checks_initial_module() {
    let files = TempDir::new().unwrap();
    let module = files.path().join("mixed.wasm");
    std::fs::write(&module, mixed_wasi_module()).unwrap();
    wasmer_command().arg("run").arg(&module).assert().success();
    wasmer_command()
        .arg("run")
        .arg(&module)
        .arg("--deny-multiple-wasi-versions")
        .assert()
        .failure()
        .stderr(contains("Found more than 1 WASI version"))
        .stderr(contains("wasi_unstable"))
        .stderr(contains("wasi_snapshot_preview1"));
}

#[test]
fn run_deny_multiple_wasi_versions_counts_versions_not_imports() {
    let files = TempDir::new().unwrap();
    let module = files.path().join("single.wasm");
    std::fs::write(
        &module,
        wat::parse_str(
            r#"(module
              (import "wasi_snapshot_preview1" "sched_yield" (func $yield (result i32)))
              (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
              (import "canonical_abi" "resource_drop_client" (func (param i32)))
              (memory (export "memory") 1)
              (func (export "_start") (call $exit (call $yield))))"#,
        )
        .unwrap(),
    )
    .unwrap();
    wasmer_command()
        .arg("run")
        .arg(&module)
        .arg("--deny-multiple-wasi-versions")
        .assert()
        .success();
}

#[test]
fn run_deny_multiple_wasi_versions_does_not_count_http_extension() {
    let files = TempDir::new().unwrap();
    let module = files.path().join("http.wasm");
    std::fs::write(
        &module,
        wat::parse_str(
            r#"(module
              (import "wasix_http_client_v1" "client::new" (func $new (param i32)))
              (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
              (memory (export "memory") 1)
              (func (export "canonical_abi_realloc") (param i32 i32 i32 i32)
                (result i32) i32.const 1024)
              (func (export "_start")
                (call $new (i32.const 0))
                (call $exit (i32.load8_u (i32.const 0)))))"#,
        )
        .unwrap(),
    )
    .unwrap();
    for flags in [vec![], vec!["--deny-multiple-wasi-versions"]] {
        wasmer_command()
            .arg("run")
            .arg(&module)
            .arg("--http-client")
            .args(flags)
            .assert()
            .success();
    }
}

#[test]
fn run_deny_multiple_wasi_versions_checks_package_entry() {
    let package = wasixv2_commands_package(None);
    std::fs::write(package.path().join("echo.wasm"), mixed_wasi_module()).unwrap();
    wasmer_command()
        .arg("run")
        .arg(package.path())
        .arg("--entrypoint=echo-args")
        .assert()
        .success();
    wasmer_command()
        .arg("run")
        .arg(package.path())
        .arg("--entrypoint=echo-args")
        .arg("--deny-multiple-wasi-versions")
        .assert()
        .failure();
}

#[test]
fn run_deny_multiple_wasi_versions_checks_exec_target() {
    let package = wasixv2_commands_package(None);
    std::fs::write(package.path().join("echo.wasm"), mixed_wasi_module()).unwrap();
    wasmer_command()
        .arg("run")
        .arg(package.path())
        .arg("--entrypoint=exec")
        .arg("/bin/echo-args")
        .assert()
        .success();
    wasmer_command()
        .arg("run")
        .arg(package.path())
        .arg("--entrypoint=exec")
        .arg("--deny-multiple-wasi-versions")
        .arg("/bin/echo-args")
        .assert()
        .failure();
}

#[test]
#[cfg_attr(
    any(feature = "v8", target_os = "windows"),
    ignore = "wasmer may not have the 'compile' command with this backend"
)]
fn run_deny_multiple_wasi_versions_checks_precompiled_module() {
    let files = TempDir::new().unwrap();
    let module = files.path().join("mixed.wasm");
    let artifact = files.path().join("mixed.wasmu");
    std::fs::write(&module, mixed_wasi_module()).unwrap();
    wasmer_command()
        .arg("compile")
        .arg(&module)
        .arg("-o")
        .arg(&artifact)
        .assert()
        .success();
    wasmer_command()
        .arg("run")
        .arg(&artifact)
        .assert()
        .success();
    wasmer_command()
        .arg("run")
        .arg(&artifact)
        .arg("--deny-multiple-wasi-versions")
        .assert()
        .failure()
        .stderr(contains("Found more than 1 WASI version"));
}

/// A package whose commands are `exec` ([`WASIXV2_EXEC_WAT`]), `echo-args`
/// ([`WASIXV2_ECHO_WAT`]), `ls` (an echo that ends with `root`) and `script`, a `#!` script
/// for `echo-args`. With `dependency`, it depends on that registry package too.
fn wasixv2_commands_package(dependency: Option<&str>) -> TempDir {
    let temp = TempDir::new().unwrap();
    let path = temp.path();
    std::fs::write(
        path.join("exec.wasm"),
        wat::parse_str(WASIXV2_EXEC_WAT).unwrap(),
    )
    .unwrap();
    std::fs::write(path.join("echo.wasm"), wasixv2_echo("")).unwrap();
    std::fs::write(path.join("ls.wasm"), wasixv2_echo("root")).unwrap();
    std::fs::write(path.join("script.sh"), "#!/bin/echo-args -x\nignored\n").unwrap();
    let dependencies = match dependency {
        Some(name) => format!("[dependencies]\n\"{name}\" = \"*\"\n"),
        None => String::new(),
    };
    let mut manifest = dependencies;
    for (name, source) in [
        ("exec", "exec.wasm"),
        ("echo-args", "echo.wasm"),
        ("ls", "ls.wasm"),
        ("script", "script.sh"),
    ] {
        manifest += &format!(
            "[[module]]\nname = \"{name}\"\nsource = \"{source}\"\n\n\
             [[command]]\nname = \"{name}\"\nmodule = \"{name}\"\nrunner = \"wasi\"\n\n"
        );
    }
    std::fs::write(path.join("wasmer.toml"), manifest).unwrap();
    temp
}

/// Every command is an executable at `/bin/<name>` and `/usr/bin/<name>`, which another
/// command can `execve`.
#[test]
fn run_wasixv2_package_commands_are_in_bin_and_usr_bin() {
    let package = wasixv2_commands_package(None);
    for dir in ["/bin", "/usr/bin"] {
        wasmer_command()
            .arg("run")
            .arg(package.path())
            .arg("--entrypoint=exec")
            .arg(format!("{dir}/echo-args"))
            .arg("hello")
            .assert()
            .success()
            .stdout(format!("{dir}/echo-args hello\n"));
    }
}

#[test]
fn run_map_commands_installs_host_bytes_and_last_alias_wins() {
    let files = TempDir::new().unwrap();
    let exec = files.path().join("exec.wasm");
    let mapped = files.path().join("mapped.wasm");
    std::fs::write(&exec, wat::parse_str(WASIXV2_EXEC_WAT).unwrap()).unwrap();
    std::fs::write(&mapped, wasixv2_echo("mapped")).unwrap();
    for dir in ["/bin", "/usr/bin"] {
        wasmer_command()
            .arg("run")
            .arg(&exec)
            .arg(format!(
                "--map-command=echo={}",
                files.path().join("missing").display()
            ))
            .arg(format!("--map-command=echo={}", mapped.display()))
            .arg(format!("{dir}/echo"))
            .arg("hello")
            .assert()
            .success()
            .stdout(format!("{dir}/echo hello\nmapped"));
    }
}

#[test]
fn run_map_commands_overrides_package_commands() {
    let package = wasixv2_commands_package(None);
    let mapped = package.path().join("mapped.wasm");
    std::fs::write(&mapped, wasixv2_echo("mapped")).unwrap();
    for dir in ["/bin", "/usr/bin"] {
        wasmer_command()
            .arg("run")
            .arg(package.path())
            .arg("--entrypoint=exec")
            .arg(format!("--map-command=echo-args={}", mapped.display()))
            .arg(format!("{dir}/echo-args"))
            .arg("hello")
            .assert()
            .success()
            .stdout(format!("{dir}/echo-args hello\nmapped"));
    }
}

#[test]
fn run_map_commands_rejects_invalid_mappings_without_panicking() {
    let files = TempDir::new().unwrap();
    let exec = files.path().join("exec.wasm");
    std::fs::write(&exec, wat::parse_str(WASIXV2_EXEC_WAT).unwrap()).unwrap();
    for mapping in [
        "missing-equals",
        "=empty-name",
        "echo=",
        "../echo=host-file",
    ] {
        wasmer_command()
            .arg("run")
            .arg(&exec)
            .arg(format!("--map-command={mapping}"))
            .assert()
            .failure()
            .stderr(contains("Invalid --map-command"));
    }
}

#[test]
fn run_http_client_requires_explicit_enablement() {
    let files = TempDir::new().unwrap();
    let module = files.path().join("http.wasm");
    // Same historical client::new result layout as wasix1/tests/http.rs.
    std::fs::write(
        &module,
        wat::parse_str(
            r#"(module
              (import "wasix_http_client_v1" "client::new" (func $new (param i32)))
              (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
              (memory (export "memory") 1)
              (func (export "canonical_abi_realloc") (param i32 i32 i32 i32)
                (result i32) i32.const 1024)
              (func (export "_start")
                (call $new (i32.const 0))
                (call $exit (i32.load8_u (i32.const 0)))))"#,
        )
        .unwrap(),
    )
    .unwrap();
    wasmer_command().arg("run").arg(&module).assert().code(1);
    wasmer_command()
        .arg("run")
        .arg(&module)
        .arg("--http-client")
        .assert()
        .success();
}

#[test]
fn run_http_client_sends_historical_request() {
    use std::{net::TcpListener, time::Duration};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}/echo", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "guest HTTP request timed out"
                    );
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("HTTP accept failed: {error}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut bytes = [0; 1024];
        while !request.ends_with(b"\r\n\r\nhi") {
            let count = stream.read(&mut bytes).unwrap();
            assert_ne!(count, 0, "guest closed before sending the request body");
            request.extend_from_slice(&bytes[..count]);
            assert!(request.len() < 8192);
        }
        let request = String::from_utf8(request).unwrap();
        assert!(request.starts_with("POST /echo HTTP/1.1\r\n"));
        assert!(request.to_ascii_lowercase().contains("\r\nx-test: cli\r\n"));
        std::io::Write::write_all(
            &mut stream,
            b"HTTP/1.1 201 Created\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
        )
        .unwrap();
    });
    let files = TempDir::new().unwrap();
    let module = files.path().join("http.wasm");
    // Request/response offsets and allocator follow the existing compatibility HTTP tests.
    let source = format!(
        r#"(module
          (import "wasix_http_client_v1" "client::new" (func $new (param i32)))
          (import "wasix_http_client_v1" "client::send" (func $send (param i32 i32)))
          (import "wasi_snapshot_preview1" "proc_exit" (func $exit (param i32)))
          (memory (export "memory") 1)
          (data (i32.const 256) "{url}")
          (data (i32.const 2048) "x-testcli")
          (data (i32.const 3000) "hi")
          (global $next (mut i32) (i32.const 4096))
          (func (export "canonical_abi_realloc") (param i32 i32 i32) (param $len i32)
            (result i32) (local $ptr i32)
            (local.set $ptr (global.get $next))
            (global.set $next (i32.and (i32.add (local.get $ptr)
              (i32.add (local.get $len) (i32.const 7))) (i32.const -8)))
            (local.get $ptr))
          (func (export "_start")
            (call $new (i32.const 0))
            (if (i32.load8_u (i32.const 0)) (then unreachable))
            (i32.store (i32.const 128) (i32.load (i32.const 4)))
            (i32.store (i32.const 132) (i32.const 256))
            (i32.store (i32.const 136) (i32.const {url_len}))
            (i32.store8 (i32.const 140) (i32.const 2))
            (i32.store (i32.const 152) (i32.const 2000))
            (i32.store (i32.const 156) (i32.const 1))
            (i32.store (i32.const 2000) (i32.const 2048))
            (i32.store (i32.const 2004) (i32.const 6))
            (i32.store (i32.const 2008) (i32.const 2054))
            (i32.store (i32.const 2012) (i32.const 3))
            (i32.store8 (i32.const 160) (i32.const 1))
            (i32.store (i32.const 168) (i32.const 3000))
            (i32.store (i32.const 172) (i32.const 2))
            (call $send (i32.const 128) (i32.const 512))
            (if (i32.load8_u (i32.const 512)) (then unreachable))
            (if (i32.ne (i32.load16_u (i32.const 516)) (i32.const 201)) (then unreachable))
            (if (i32.load8_u (i32.const 528)) (then unreachable))
            (if (i32.ne (i32.load (i32.const 536)) (i32.const 5)) (then unreachable))
            (if (i32.ne (i32.load (i32.load (i32.const 532))) (i32.const 1819043176)) (then unreachable))
            (call $exit (i32.const 0))))"#,
        url_len = url.len(),
    );
    std::fs::write(&module, wat::parse_str(source).unwrap()).unwrap();
    let result = wasmer_command()
        .arg("run")
        .arg(&module)
        .arg("--http-client")
        .output()
        .unwrap();
    server.join().unwrap();
    result.assert().success();
}

/// A command that is a `#!` script runs its interpreter, here another command, with the
/// arguments Linux passes: the interpreter, its argument, the script's path, then the rest.
#[test]
fn run_wasixv2_package_script_command_runs_its_interpreter() {
    let package = wasixv2_commands_package(None);
    wasmer_command()
        .arg("run")
        .arg(package.path())
        .arg("--entrypoint=script")
        .arg("a")
        .arg("b")
        .assert()
        .success()
        .stdout("/bin/echo-args -x /bin/script a b\n");
}

/// A `--volume` at `/bin` hides the package's commands there: `wasmer run` says so.
#[test]
fn run_wasixv2_package_command_hidden_by_a_volume_is_explained() {
    let package = wasixv2_commands_package(None);
    let empty = TempDir::new().unwrap();
    wasmer_command()
        .arg("run")
        .arg(package.path())
        .arg(format!("--volume={}:/bin", empty.path().display()))
        .arg("--entrypoint=echo-args")
        .assert()
        .failure()
        .stderr(contains(
            "the package's command /bin/echo-args is hidden by the volume mounted at /bin",
        ))
        .stderr(contains("os error 2"));
}

/// Commands of every runner are files in `/bin`: a WCGI command's atom is a WASI program and
/// runs, a WASM-4 cartridge serves no ABI and `execve` fails with `ENOEXEC`.
#[test]
fn run_wasixv2_package_commands_of_other_runners_run_by_their_format() {
    let package = wasixv2_commands_package(None);
    let path = package.path();
    let cartridge = r#"(module (memory (export "memory") 1) (func (export "start")))"#;
    std::fs::write(path.join("game.wasm"), wat::parse_str(cartridge).unwrap()).unwrap();
    let mut manifest = std::fs::read_to_string(path.join("wasmer.toml")).unwrap();
    manifest += "[[module]]\nname = \"game\"\nsource = \"game.wasm\"\n\n\
                 [[command]]\nname = \"game\"\nmodule = \"game\"\nrunner = \"wasm4\"\n\n\
                 [[command]]\nname = \"cgi\"\nmodule = \"echo-args\"\nrunner = \"wcgi\"\n";
    std::fs::write(path.join("wasmer.toml"), manifest).unwrap();
    wasmer_command()
        .arg("run")
        .arg(path)
        .arg("--entrypoint=exec")
        .arg("/bin/cgi")
        .arg("x")
        .assert()
        .success()
        .stdout("/bin/cgi x\n");
    // ENOEXEC
    wasmer_command()
        .arg("run")
        .arg(path)
        .arg("--entrypoint=exec")
        .arg("/bin/game")
        .assert()
        .code(8)
        .stdout("");
}

/// A package command that cannot instantiate is a plain error of `wasmer run`, exit status 1,
/// not the SIGSEGV an image the guest `execve`s dies of.
#[test]
fn run_wasixv2_package_command_that_does_not_instantiate_is_an_error() {
    let temp = TempDir::new().unwrap();
    let wat = r#"(module (import "wasixv2" "no_such_call" (func)) (memory (export "memory") 1)
                 (func (export "_start")))"#;
    std::fs::write(temp.path().join("bad.wasm"), wat::parse_str(wat).unwrap()).unwrap();
    std::fs::write(
        temp.path().join("wasmer.toml"),
        "[[module]]\nname = \"bad\"\nsource = \"bad.wasm\"\n\n\
         [[command]]\nname = \"bad\"\nmodule = \"bad\"\nrunner = \"wasi\"\n",
    )
    .unwrap();
    let output = wasmer_command()
        .arg("run")
        .arg(temp.path())
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("instantiation failed"), "{stderr}");
    assert!(!stderr.contains("SIGSEGV"), "{stderr}");
}

/// A package `wasmer-tests/tools`: the commands `ls` and `v1-echo` ([`WASI_ECHO_WAT`], a WASI
/// program), the command `echo-args` ([`WASIXV2_ECHO_WAT`] ending with `tools`), and in the
/// volume at `/opt` a `#!` script for it, `/opt/hello`.
fn wasixv2_tools_package() -> TempDir {
    let package = TempDir::new().unwrap();
    let path = package.path();
    std::fs::write(path.join("echo.wasm"), wasixv2_echo("tools")).unwrap();
    let v1_echo = wat::parse_str(WASI_ECHO_WAT).unwrap();
    std::fs::write(path.join("v1-echo.wasm"), v1_echo).unwrap();
    std::fs::create_dir(path.join("opt")).unwrap();
    write_executable(&path.join("opt/hello"), "#!/bin/echo-args\n");
    std::fs::write(
        path.join("wasmer.toml"),
        "[package]\nname = \"wasmer-tests/tools\"\nversion = \"0.1.0\"\n\n\
         [[module]]\nname = \"echo-args\"\nsource = \"echo.wasm\"\n\n\
         [[module]]\nname = \"v1-echo\"\nsource = \"v1-echo.wasm\"\n\n\
         [fs]\n\"/opt\" = \"opt\"\n\n\
         [[command]]\nname = \"echo-args\"\nmodule = \"echo-args\"\nrunner = \"wasi\"\n\n\
         [[command]]\nname = \"ls\"\nmodule = \"echo-args\"\nrunner = \"wasi\"\n\n\
         [[command]]\nname = \"v1-echo\"\nmodule = \"v1-echo\"\nrunner = \"wasi\"\n",
    )
    .unwrap();
    package
}

/// [`wasixv2_tools_package`] built into `out`, laid out as a local registry, with its `.webc`
/// file at [`TOOLS_WEBC`].
fn wasixv2_tools_registry(out: &Path) -> std::path::PathBuf {
    let package = wasixv2_tools_package();
    let registry = out.join("registry");
    std::fs::create_dir_all(registry.join("wasmer-tests/tools")).unwrap();
    let webc = registry.join(TOOLS_WEBC);
    wasmer_command()
        .arg("-q")
        .arg("package")
        .arg("build")
        .arg(package.path())
        .arg("-o")
        .arg(&webc)
        .assert()
        .success();
    registry
}

/// Where [`wasixv2_tools_registry`] puts the package's `.webc` file, under the registry.
const TOOLS_WEBC: &str = "wasmer-tests/tools/0.1.0.webc";

/// `--use` adds a package's commands to `/bin` and `/usr/bin` and mounts its volumes, for a
/// module as for a package, under the package's own commands. The package is a name found in
/// a local registry given to `--use`, a `.webc` file, or a directory with a `wasmer.toml`.
#[cfg(unix)]
#[test]
fn run_wasixv2_use_adds_a_packages_commands_and_volumes() {
    use std::ffi::OsStr;

    let out = TempDir::new().unwrap();
    let registry = wasixv2_tools_registry(out.path());
    let webc = registry.join(TOOLS_WEBC);
    let dir = wasixv2_tools_package();
    let exec = out.path().join("exec.wasm");
    std::fs::write(&exec, wat::parse_str(WASIXV2_EXEC_WAT).unwrap()).unwrap();
    let package = wasixv2_commands_package(None);
    let uses: [&[&OsStr]; 3] = [
        &[registry.as_os_str(), OsStr::new("wasmer-tests/tools")],
        &[webc.as_os_str()],
        &[dir.path().as_os_str()],
    ];
    for uses in uses {
        let use_tools = |cmd: &mut Command| {
            cmd.arg("run").arg("--offline");
            for used in uses {
                cmd.arg("--use").arg(used);
            }
        };
        let mut cmd = wasmer_command();
        use_tools(&mut cmd);
        cmd.arg(&exec)
            .arg("/usr/bin/echo-args")
            .arg("hi")
            .assert()
            .success()
            .stdout("/usr/bin/echo-args hi\ntools");
        let mut cmd = wasmer_command();
        use_tools(&mut cmd);
        cmd.arg(&exec)
            .arg("/opt/hello")
            .assert()
            .success()
            .stdout("/bin/echo-args /opt/hello\ntools");
        // A package's own `echo-args` wins over the used one's.
        let mut cmd = wasmer_command();
        use_tools(&mut cmd);
        cmd.arg(package.path())
            .arg("--entrypoint=exec")
            .arg("/bin/echo-args")
            .assert()
            .success()
            .stdout("/bin/echo-args\n");
    }
}

/// Prints its arguments after argv[0], separated by spaces and ended by a newline (WASI
/// preview1, which the v1 compatibility ABI serves).
const WASI_ECHO_WAT: &str = r#"
    (module
      (import "wasi_snapshot_preview1" "args_sizes_get" (func $sizes (param i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "args_get" (func $args (param i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 8) " \n")
      (func $print (param $p i32) (param $len i32)
        (i32.store (i32.const 16) (local.get $p))
        (i32.store (i32.const 20) (local.get $len))
        (drop (call $fd_write (i32.const 1) (i32.const 16) (i32.const 1) (i32.const 24))))
      (func $strlen (param $p i32) (result i32) (local $n i32)
        (block $done (loop $next
          (br_if $done (i32.eqz (i32.load8_u (i32.add (local.get $p) (local.get $n)))))
          (local.set $n (i32.add (local.get $n) (i32.const 1)))
          (br $next)))
        (local.get $n))
      (func (export "_start") (local $i i32) (local $arg i32)
        (drop (call $sizes (i32.const 0) (i32.const 4)))
        (drop (call $args (i32.const 1024) (i32.const 2048)))
        (local.set $i (i32.const 1))
        (block $done (loop $next
          (br_if $done (i32.ge_u (local.get $i) (i32.load (i32.const 0))))
          (if (i32.gt_u (local.get $i) (i32.const 1)) (then (call $print (i32.const 8) (i32.const 1))))
          (local.set $arg (i32.load (i32.add (i32.const 1024) (i32.shl (local.get $i) (i32.const 2)))))
          (call $print (local.get $arg) (call $strlen (local.get $arg)))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br $next)))
        (call $print (i32.const 9) (i32.const 1))))
"#;

/// The root package's commands win over a dependency's of the same name (`ls`), and a
/// dependency's commands (`v1-echo`, a WASI program) run from the root's. The dependency comes
/// offline from a local registry given to `--use`, or to the deprecated `--include-webc`, which
/// warns. (A `.webc` file that `wasmer package build` makes carries no name, so it cannot be
/// the dependency.)
#[cfg(unix)]
#[test]
fn run_wasixv2_package_with_dependency_commands() {
    let out = TempDir::new().unwrap();
    let registry = wasixv2_tools_registry(out.path());
    let package = wasixv2_commands_package(Some("wasmer-tests/tools"));
    let run = |option: &str, args: &[&str]| {
        let mut cmd = wasmer_command();
        cmd.arg("run")
            .arg("--offline")
            .arg(option)
            .arg(&registry)
            .arg(package.path())
            .arg("--entrypoint=exec")
            .args(args);
        cmd.assert()
    };
    run("--use", &["/bin/ls"]).success().stdout("/bin/ls\nroot");
    run("--use", &["/usr/bin/v1-echo", "from", "tools"])
        .success()
        .stdout("from tools\n");
    run("--include-webc", &["/bin/ls"])
        .success()
        .stdout("/bin/ls\nroot")
        .stderr(contains("option is deprecated: give the `.webc` file"));
}

/// A host `#!` script inside a `--volume` runs as the interpreter it names, which is resolved
/// in the guest's filesystem.
#[cfg(unix)]
#[test]
fn run_wasixv2_host_script_runs_its_interpreter() {
    let temp = TempDir::new().unwrap();
    write_executable(&temp.path().join("echo.wasm"), wasixv2_echo(""));
    let script = temp.path().join("script");
    write_executable(&script, "#!/work/echo.wasm  -v \n");
    wasmer_command()
        .arg("run")
        .arg(format!("--volume={}:/work", temp.path().display()))
        .arg(&script)
        .arg("x")
        .assert()
        .success()
        .stdout("/work/echo.wasm -v /work/script x\n");
}

/// Five scripts may hand over in a row, as on Linux; a sixth fails with `ELOOP`. A script whose
/// interpreter is neither WebAssembly nor a script fails with `ENOEXEC`, and one whose
/// interpreter is not in the guest's filesystem with `ENOENT`.
#[cfg(unix)]
#[test]
fn run_wasixv2_host_script_errors() {
    let temp = TempDir::new().unwrap();
    write_executable(&temp.path().join("echo.wasm"), wasixv2_echo(""));
    write_executable(&temp.path().join("s6"), "#!/work/echo.wasm\n");
    for n in 1..=5 {
        let script = format!("#!/work/s{}\n", n + 1);
        write_executable(&temp.path().join(format!("s{n}")), script);
    }
    write_executable(&temp.path().join("text"), "plain text\n");
    write_executable(&temp.path().join("bad"), "#!/work/text\n");
    let volume = format!("--volume={}:/work", temp.path().display());
    wasmer_command()
        .arg("run")
        .arg(&volume)
        .arg(temp.path().join("s2"))
        .assert()
        .success()
        .stdout("/work/echo.wasm /work/s6 /work/s5 /work/s4 /work/s3 /work/s2\n");
    wasmer_command()
        .arg("run")
        .arg(&volume)
        .arg(temp.path().join("s1"))
        .assert()
        .failure()
        .stderr(contains("cannot execute /work/s1"))
        .stderr(contains("os error 40"));
    wasmer_command()
        .arg("run")
        .arg(&volume)
        .arg(temp.path().join("bad"))
        .assert()
        .failure()
        .stderr(contains("cannot execute /work/bad"))
        .stderr(contains("os error 8"));
    wasmer_command()
        .arg("run")
        .arg(temp.path().join("s6"))
        .assert()
        .failure()
        .stderr(contains("cannot execute /run/wasmer/script/s6"))
        .stderr(contains("os error 2"));
}

/// A host script outside every `--volume` is read from its directory, which `wasmer run` maps
/// read-only to `/run/wasmer/script`; its interpreter comes from the guest's filesystem.
#[cfg(unix)]
#[test]
fn run_wasixv2_host_script_outside_every_volume_runs() {
    let tools = TempDir::new().unwrap();
    write_executable(&tools.path().join("echo.wasm"), wasixv2_echo(""));
    let scripts = TempDir::new().unwrap();
    let script = scripts.path().join("script");
    write_executable(&script, "#!/work/echo.wasm -v\n");
    wasmer_command()
        .arg("run")
        .arg(format!("--volume={}:/work", tools.path().display()))
        .arg(&script)
        .arg("x")
        .assert()
        .success()
        .stdout("/work/echo.wasm -v /run/wasmer/script/script x\n");
}

/// Prints `uname -n` and `uname -r`, space-separated, and exits with its effective uid.
const WASIXV2_UNAME_WAT: &str = r#"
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
        ;; nodename is the second 65-byte field of `struct new_utsname`, release the third.
        (call $print (i32.const 1089))
        (drop (call $write (i32.const 1) (i32.const 8) (i32.const 1)))
        (call $print (i32.const 1154))
        (call $exit_group (call $geteuid))
        unreachable))
"#;

#[test]
fn run_wasixv2_reports_the_configured_uname_and_user() {
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("uname.wat");
    std::fs::write(&module_file, WASIXV2_UNAME_WAT).unwrap();

    wasmer_command()
        .arg("run")
        .args([
            "--user",
            "42:7",
            "--hostname",
            "box",
            "--uname-release",
            "6.1.0",
        ])
        .arg(&module_file)
        .assert()
        .code(42)
        .stdout("box 6.1.0");
    wasmer_command()
        .arg("run")
        .arg(&module_file)
        .assert()
        .code(1)
        .stdout("localhost 7.2.0-wasixv2");
    wasmer_command()
        .arg("run")
        .args(["--uname-release", &"x".repeat(65)])
        .arg(&module_file)
        .assert()
        .failure()
        .stderr(contains("invalid --uname-release"));
}

/// Prints each environment string on a line (WASI preview1, which the v1 compatibility ABI
/// serves).
const WASI_ENV_WAT: &str = r#"
    (module
      (import "wasi_snapshot_preview1" "environ_sizes_get" (func $sizes (param i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "environ_get" (func $env (param i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "fd_write" (func $fd_write (param i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 8) "\n")
      (func $print (param $p i32) (param $len i32)
        (i32.store (i32.const 16) (local.get $p))
        (i32.store (i32.const 20) (local.get $len))
        (drop (call $fd_write (i32.const 1) (i32.const 16) (i32.const 1) (i32.const 24))))
      (func $strlen (param $p i32) (result i32) (local $n i32)
        (block $done (loop $next
          (br_if $done (i32.eqz (i32.load8_u (i32.add (local.get $p) (local.get $n)))))
          (local.set $n (i32.add (local.get $n) (i32.const 1)))
          (br $next)))
        (local.get $n))
      (func (export "_start") (local $i i32) (local $entry i32)
        (drop (call $sizes (i32.const 0) (i32.const 4)))
        (drop (call $env (i32.const 1024) (i32.const 4096)))
        (block $done (loop $next
          (br_if $done (i32.ge_u (local.get $i) (i32.load (i32.const 0))))
          (local.set $entry (i32.load (i32.add (i32.const 1024) (i32.shl (local.get $i) (i32.const 2)))))
          (call $print (local.get $entry) (call $strlen (local.get $entry)))
          (call $print (i32.const 8) (i32.const 1))
          (local.set $i (i32.add (local.get $i) (i32.const 1)))
          (br $next)))))
"#;

/// A program starts with the machine user's `HOME` and a `PATH` that finds package commands,
/// which `--env` overrides.
#[test]
fn run_wasixv2_starts_with_a_default_home_and_path() {
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("env.wat");
    std::fs::write(&module_file, WASI_ENV_WAT).unwrap();

    wasmer_command()
        .arg("run")
        .arg(&module_file)
        .assert()
        .success()
        .stdout("HOME=/home/user\nPATH=/usr/local/bin:/bin:/usr/bin\n");
    wasmer_command()
        .arg("run")
        .args(["--user", "0", "--env", "PATH=/bin", "--env", "A=b"])
        .arg(&module_file)
        .assert()
        .success()
        .stdout("HOME=/root\nPATH=/bin\nA=b\n");
}

/// Binds TCP port 80, then creates `/f`, gives it to uid 1234, makes it mode 0 and opens it for
/// reading: all things only root may do. Exits with 0, or with the number of the step that
/// failed after printing its errno as a decimal number.
const WASIXV2_ROOT_ONLY_WAT: &str = r#"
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
        (local $errno i32)
        (if (i32.lt_s (local.get $v) (i32.const 0))
          (then
            (local.set $errno (i32.sub (i32.const 0) (local.get $v)))
            ;; Two decimal digits.
            (i32.store8 (i32.const 0)
              (i32.add (i32.const 48) (i32.div_u (local.get $errno) (i32.const 10))))
            (i32.store8 (i32.const 1)
              (i32.add (i32.const 48) (i32.rem_u (local.get $errno) (i32.const 10))))
            (drop (call $write (i32.const 1) (i32.const 0) (i32.const 2)))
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

#[test]
fn run_wasixv2_as_root_binds_low_ports_and_overrides_file_permissions() {
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("root.wat");
    std::fs::write(&module_file, WASIXV2_ROOT_ONLY_WAT).unwrap();

    wasmer_command()
        .arg("run")
        .args(["--user", "0"])
        .arg(&module_file)
        .assert()
        .success()
        .stdout("");
    // The default user is unprivileged: binding port 80 is EACCES.
    wasmer_command()
        .arg("run")
        .arg(&module_file)
        .assert()
        .code(2)
        .stdout("13");
}

/// Prints `/msg.txt`, then opens `/etc/hosts` and creates `/new.txt`. Exits with 0, or the
/// errno of the first call that failed.
const WASIXV2_ROOT_VOLUME_WAT: &str = r#"
    (module
      (import "wasixv2" "openat" (func $openat (param i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "read" (func $read (param i32 i32 i32) (result i32)))
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit_group (param i32)))
      (memory (export "memory") 1)
      (data (i32.const 16) "/msg.txt\00")
      (data (i32.const 32) "/etc/hosts\00")
      (data (i32.const 48) "/new.txt\00")
      (func $check (param $ret i32) (result i32)
        (if (i32.lt_s (local.get $ret) (i32.const 0))
          (then (call $exit_group (i32.sub (i32.const 0) (local.get $ret))) unreachable))
        (local.get $ret))
      (func (export "_start")
        (local $fd i32)
        (local.set $fd (call $check
          (call $openat (i32.const -100) (i32.const 16) (i32.const 0) (i32.const 0))))
        (drop (call $write (i32.const 1) (i32.const 1024)
          (call $check (call $read (local.get $fd) (i32.const 1024) (i32.const 512)))))
        (drop (call $check
          (call $openat (i32.const -100) (i32.const 32) (i32.const 0) (i32.const 0))))
        ;; O_WRONLY | O_CREAT, 0644
        (drop (call $check
          (call $openat (i32.const -100) (i32.const 48) (i32.const 0x41) (i32.const 420))))
        (call $exit_group (i32.const 0))
        unreachable))
"#;

/// A package directory whose `fs` table maps its `root/` to `/`.
fn root_volume_package_dir() -> TempDir {
    let temp = TempDir::new().unwrap();
    let wasm = wat::parse_str(WASIXV2_ROOT_VOLUME_WAT).unwrap();
    std::fs::write(temp.path().join("main.wasm"), wasm).unwrap();
    std::fs::create_dir(temp.path().join("root")).unwrap();
    std::fs::write(temp.path().join("root/msg.txt"), "from the root volume\n").unwrap();
    std::fs::write(
        temp.path().join("wasmer.toml"),
        r#"
            [[module]]
            name = "main"
            source = "main.wasm"

            [fs]
            "/" = "root"

            [[command]]
            name = "main"
            module = "main"
            runner = "wasi"
        "#,
    )
    .unwrap();
    temp
}

/// A volume at `/` is a layer of the root, under the machine's own `/etc` and `/tmp`; changes
/// stay in memory.
#[test]
fn run_package_with_a_root_volume() {
    let package = root_volume_package_dir();
    wasmer_command()
        .arg("run")
        .arg(package.path())
        .assert()
        .success()
        .stdout("from the root volume\n");
    assert!(!package.path().join("root/new.txt").exists());

    let out = TempDir::new().unwrap();
    let webc = out.path().join("root-volume.webc");
    wasmer_command()
        .arg("-q")
        .arg("package")
        .arg("build")
        .arg(package.path())
        .arg("-o")
        .arg(&webc)
        .assert()
        .success();
    drop(package);
    wasmer_command()
        .arg("run")
        .arg(&webc)
        .assert()
        .success()
        .stdout("from the root volume\n");
}

/// Prints `ready`, then waits in `ppoll` with nothing to poll and no timeout, forever.
const WASIXV2_BLOCK_WAT: &str = r#"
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

/// Blocks `SIGINT`, prints `ready`, then waits for it with `rt_sigtimedwait` and exits with the
/// number of the signal it took, or 100 + errno.
const WASIXV2_SIGWAIT_WAT: &str = r#"
    (module
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "rt_sigprocmask" (func $sigprocmask (param i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "rt_sigtimedwait_time64"
        (func $sigtimedwait (param i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit_group (param i32)))
      (memory (export "memory") 1)
      ;; The set {SIGINT}.
      (data (i32.const 8) "\02\00\00\00\00\00\00\00")
      (data (i32.const 16) "ready\n")
      (func (export "_start")
        (local $ret i32)
        ;; SIG_BLOCK
        (local.set $ret (call $sigprocmask (i32.const 0) (i32.const 8) (i32.const 0) (i32.const 8)))
        (if (i32.lt_s (local.get $ret) (i32.const 0))
          (then (call $exit_group (i32.sub (i32.const 100) (local.get $ret)))))
        (drop (call $write (i32.const 1) (i32.const 16) (i32.const 6)))
        (local.set $ret
          (call $sigtimedwait (i32.const 8) (i32.const 256) (i32.const 0) (i32.const 8)))
        (if (i32.lt_s (local.get $ret) (i32.const 0))
          (then (call $exit_group (i32.sub (i32.const 100) (local.get $ret)))))
        (call $exit_group (local.get $ret))
        unreachable))
"#;

/// Blocks `SIGINT`, prints `ready`, then waits in `ppoll` forever: Ctrl-C never reaches it.
const WASIXV2_DEAF_WAT: &str = r#"
    (module
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "rt_sigprocmask" (func $sigprocmask (param i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "ppoll_time64" (func $ppoll (param i32 i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      ;; The set {SIGINT}.
      (data (i32.const 8) "\02\00\00\00\00\00\00\00")
      (data (i32.const 16) "ready\n")
      (func (export "_start")
        ;; SIG_BLOCK
        (drop (call $sigprocmask (i32.const 0) (i32.const 8) (i32.const 0) (i32.const 8)))
        (drop (call $write (i32.const 1) (i32.const 16) (i32.const 6)))
        (loop $forever
          (drop (call $ppoll (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 8)))
          (br $forever))))
"#;

/// Ignores `SIGINT`, prints `ready`, then waits in `ppoll` forever: the kernel discards every
/// Ctrl-C.
const WASIXV2_IGNORE_SIGINT_WAT: &str = r#"
    (module
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "rt_sigaction" (func $sigaction (param i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "ppoll_time64" (func $ppoll (param i32 i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      ;; struct sigaction with SIG_IGN.
      (data (i32.const 32) "\01\00\00\00")
      (data (i32.const 16) "ready\n")
      (func (export "_start")
        (drop (call $sigaction (i32.const 2) (i32.const 32) (i32.const 0) (i32.const 8)))
        (drop (call $write (i32.const 1) (i32.const 16) (i32.const 6)))
        (loop $forever
          (drop (call $ppoll (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 8)))
          (br $forever))))
"#;

/// Blocks `SIGINT`, prints `ready`, then takes four `SIGINT`s one by one with `rt_sigtimedwait`
/// and exits with 4, or 100 + errno.
const WASIXV2_SIGWAIT_FOUR_WAT: &str = r#"
    (module
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "rt_sigprocmask" (func $sigprocmask (param i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "rt_sigtimedwait_time64"
        (func $sigtimedwait (param i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit_group (param i32)))
      (memory (export "memory") 1)
      ;; The set {SIGINT}.
      (data (i32.const 8) "\02\00\00\00\00\00\00\00")
      (data (i32.const 16) "ready\n")
      (func (export "_start")
        (local $ret i32)
        (local $taken i32)
        ;; SIG_BLOCK
        (drop (call $sigprocmask (i32.const 0) (i32.const 8) (i32.const 0) (i32.const 8)))
        (drop (call $write (i32.const 1) (i32.const 16) (i32.const 6)))
        (loop $next
          (local.set $ret
            (call $sigtimedwait (i32.const 8) (i32.const 256) (i32.const 0) (i32.const 8)))
          (if (i32.lt_s (local.get $ret) (i32.const 0))
            (then (call $exit_group (i32.sub (i32.const 100) (local.get $ret)))))
          (local.set $taken (i32.add (local.get $taken) (i32.const 1)))
          (br_if $next (i32.lt_u (local.get $taken) (i32.const 4))))
        (call $exit_group (local.get $taken))
        unreachable))
"#;

/// Prints `ready`, then spins without ever making a syscall.
const WASIXV2_SPIN_WAT: &str = r#"
    (module
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 16) "ready\n")
      (func (export "_start")
        (drop (call $write (i32.const 1) (i32.const 16) (i32.const 6)))
        (loop $forever (br $forever))))
"#;

/// Runs `wat` with `wasmer run --no-tty`, waits for it to print `ready`, sends the `wasmer` process
/// `signals`, a little apart, and returns how it exited. Every signal but the last must leave
/// it running.
#[cfg(unix)]
fn run_guest_and_signal(wat: &str, signals: &[i32]) -> ExitStatus {
    use std::io::{BufRead, BufReader};
    use std::time::{Duration, Instant};

    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("guest.wat");
    std::fs::write(&module_file, wat).unwrap();
    let mut child = wasmer_command()
        .arg("run")
        .arg("--no-tty")
        .arg(&module_file)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert_eq!(line, "ready\n");
    for (i, &sig) in signals.iter().enumerate() {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(200));
            assert!(child.try_wait().unwrap().is_none(), "wasmer exited early");
        }
        assert_eq!(unsafe { libc::kill(child.id() as libc::pid_t, sig) }, 0);
    }
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("wasmer did not exit after the signal");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Installs a WASIX v1 signal callback, prints `ready`, and waits for the forwarded signal.
/// The callback exits with 64 + the signal number, so a CLI error exit cannot look like SIGHUP.
#[cfg(unix)]
const WASIX1_SIGNAL_HANDLER_WAT: &str = r#"
    (module
      (import "wasix_32v1" "callback_signal" (func $callback (param i32 i32)))
      (import "wasix_32v1" "proc_exit2" (func $exit (param i32)))
      (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
      (import "wasi_snapshot_preview1" "sched_yield" (func $yield (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 8) "\20\00\00\00\06\00\00\00")
      (data (i32.const 32) "ready\n")
      (data (i32.const 48) "__wasm_signal")
      (func (export "__wasm_signal") (param $sig i32)
        (call $exit (i32.add (i32.const 64) (local.get $sig))))
      (func (export "_start")
        (call $callback (i32.const 48) (i32.const 13))
        (drop (call $write (i32.const 1) (i32.const 8) (i32.const 1) (i32.const 16)))
        (loop $wait
          (drop (call $yield))
          (br $wait))))
"#;

/// Installs WASIX v2 handlers for SIGHUP, SIGUSR1, SIGUSR2, and SIGTERM and waits in `ppoll`.
/// The handler exits with 64 + the signal number.
#[cfg(unix)]
const WASIXV2_SIGNAL_HANDLER_WAT: &str = r#"
    (module
      (import "wasixv2" "signal_callback_register" (func $register (param i32 i32) (result i32)))
      (import "wasixv2" "rt_sigaction" (func $sigaction (param i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "ppoll_time64" (func $ppoll (param i32 i32 i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit (param i32)))
      (memory (export "memory") 2)
      (global (export "__stack_pointer") (mut i32) (i32.const 131072))
      (table (export "__indirect_function_table") 3 funcref)
      (elem (i32.const 1) $trampoline $handler)
      (type $signal_handler (func (param i32)))
      (data (i32.const 16) "ready\n")
      ;; struct sigaction with handler table index 2.
      (data (i32.const 32) "\02")
      (func $trampoline (param $sig i32) (param i32) (param $uctx i32)
        ;; ucontext_t.uc_mcontext contains the handler table index at offset 160.
        (call_indirect (type $signal_handler) (local.get $sig) (i32.load offset=160 (local.get $uctx))))
      (func $handler (type $signal_handler) (param $sig i32)
        (call $exit (i32.add (i32.const 64) (local.get $sig))))
      (func (export "_start")
        (if (call $register (i32.const 1) (i32.const 0)) (then unreachable))
        (if (call $sigaction (i32.const 1) (i32.const 32) (i32.const 0) (i32.const 8)) (then unreachable))
        (if (call $sigaction (i32.const 10) (i32.const 32) (i32.const 0) (i32.const 8)) (then unreachable))
        (if (call $sigaction (i32.const 12) (i32.const 32) (i32.const 0) (i32.const 8)) (then unreachable))
        (if (call $sigaction (i32.const 15) (i32.const 32) (i32.const 0) (i32.const 8)) (then unreachable))
        (drop (call $write (i32.const 1) (i32.const 16) (i32.const 6)))
        (loop $wait
          (drop (call $ppoll (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 8)))
          (br $wait))))
"#;

/// A host `SIGUSR1` or `SIGUSR2` reaches the WASIX v1 guest's handler: neither is taken for
/// a Wasm interrupt request. See <https://github.com/wasmerio/wasmer/pull/6883>.
#[cfg(unix)]
#[test]
fn run_wasix1_forwards_user_signals_to_the_guest() {
    for (host, guest) in [(libc::SIGUSR1, 10), (libc::SIGUSR2, 12)] {
        let status = run_guest_and_signal(WASIX1_SIGNAL_HANDLER_WAT, &[host]);
        assert_eq!(status.code(), Some(64 + guest), "{status}");
    }
}

/// A host `SIGUSR1` or `SIGUSR2` reaches the WASIX v2 guest's handler: neither is taken for
/// a Wasm interrupt request. See <https://github.com/wasmerio/wasmer/pull/6883>.
#[cfg(unix)]
#[test]
fn run_wasixv2_forwards_user_signals_to_the_guest() {
    for (host, guest) in [(libc::SIGUSR1, 10), (libc::SIGUSR2, 12)] {
        let status = run_guest_and_signal(WASIXV2_SIGNAL_HANDLER_WAT, &[host]);
        assert_eq!(status.code(), Some(64 + guest), "{status}");
    }
}

/// Host SIGHUP and SIGTERM reach a WASIX v1 guest's registered signal callback.
/// See <https://github.com/wasmerio/wasmer/pull/7050>.
#[cfg(unix)]
#[test]
fn run_wasix1_forwards_sighup_and_sigterm_to_the_guest_handler() {
    for (host, guest) in [(libc::SIGHUP, 1), (libc::SIGTERM, 15)] {
        let status = run_guest_and_signal(WASIX1_SIGNAL_HANDLER_WAT, &[host]);
        assert_eq!(
            status.code(),
            Some(64 + guest),
            "host signal {host}: {status}"
        );
    }
}

/// Host SIGHUP and SIGTERM reach a WASIX v2 guest's installed handlers.
/// See <https://github.com/wasmerio/wasmer/pull/7050>.
#[cfg(unix)]
#[test]
fn run_wasixv2_forwards_sighup_and_sigterm_to_the_guest_handler() {
    for (host, guest) in [(libc::SIGHUP, 1), (libc::SIGTERM, 15)] {
        let status = run_guest_and_signal(WASIXV2_SIGNAL_HANDLER_WAT, &[host]);
        assert_eq!(
            status.code(),
            Some(64 + guest),
            "host signal {host}: {status}"
        );
    }
}

/// Without a WASIX v1 signal callback, the guest takes the default SIGTERM action.
/// See <https://github.com/wasmerio/wasmer/pull/7050>.
#[cfg(unix)]
#[test]
fn run_wasix1_forwards_sigterm_to_the_guest() {
    use std::os::unix::process::ExitStatusExt as _;

    let wat = r#"
        (module
          (import "wasi_snapshot_preview1" "fd_write" (func $write (param i32 i32 i32 i32) (result i32)))
          (import "wasi_snapshot_preview1" "sched_yield" (func $yield (result i32)))
          (memory (export "memory") 1)
          (data (i32.const 8) "\20\00\00\00\06\00\00\00")
          (data (i32.const 32) "ready\n")
          (func (export "_start")
            (drop (call $write (i32.const 1) (i32.const 8) (i32.const 1) (i32.const 16)))
            (loop $wait
              (drop (call $yield))
              (br $wait))))
    "#;
    let status = run_guest_and_signal(wat, &[libc::SIGTERM]);
    assert_eq!(status.signal(), None, "wasmer died of the signal: {status}");
    assert_eq!(status.code(), Some(128 + 15));
}

/// A host `SIGTERM` reaches the guest, which has no handler and so dies of the default action:
/// `wasmer` exits with 128 + 15 itself rather than being killed by the signal.
/// See <https://github.com/wasmerio/wasmer/pull/7050>.
#[cfg(unix)]
#[test]
fn run_wasixv2_forwards_sigterm_to_the_guest() {
    use std::os::unix::process::ExitStatusExt as _;

    let status = run_guest_and_signal(WASIXV2_BLOCK_WAT, &[libc::SIGTERM]);
    assert_eq!(status.signal(), None, "wasmer died of the signal: {status}");
    assert_eq!(status.code(), Some(128 + 15));
}

/// A guest that waits for `SIGINT` takes the host's.
#[cfg(unix)]
#[test]
fn run_wasixv2_delivers_sigint_to_a_waiting_guest() {
    let status = run_guest_and_signal(WASIXV2_SIGWAIT_WAT, &[libc::SIGINT]);
    assert_eq!(status.code(), Some(2), "{status}");
}

/// The third Ctrl-C ends `wasmer` with 130 even when the guest never takes them.
#[cfg(unix)]
#[test]
fn run_wasixv2_exits_on_the_third_sigint() {
    use std::os::unix::process::ExitStatusExt as _;

    let sigints = [libc::SIGINT; 3];
    let status = run_guest_and_signal(WASIXV2_DEAF_WAT, &sigints);
    assert_eq!(status.signal(), None, "wasmer died of the signal: {status}");
    assert_eq!(status.code(), Some(130));
}

/// A guest that ignores `SIGINT` never takes a Ctrl-C either: the third ends `wasmer` with 130.
#[cfg(unix)]
#[test]
fn run_wasixv2_exits_on_the_third_sigint_a_guest_ignores() {
    use std::os::unix::process::ExitStatusExt as _;

    let sigints = [libc::SIGINT; 3];
    let status = run_guest_and_signal(WASIXV2_IGNORE_SIGINT_WAT, &sigints);
    assert_eq!(status.signal(), None, "wasmer died of the signal: {status}");
    assert_eq!(status.code(), Some(130));
}

/// Ctrl-C only forces an exit while the guest leaves the earlier ones untaken: a guest that takes
/// every one of them keeps running past the third.
#[cfg(unix)]
#[test]
fn run_wasixv2_keeps_a_guest_that_takes_each_sigint() {
    let sigints = [libc::SIGINT; 4];
    let status = run_guest_and_signal(WASIXV2_SIGWAIT_FOUR_WAT, &sigints);
    assert_eq!(status.code(), Some(4), "{status}");
}

/// A guest spinning without syscalls still dies of a signal left at its default.
#[cfg(unix)]
#[test]
fn run_wasixv2_signals_a_busy_guest() {
    let status = run_guest_and_signal(WASIXV2_SPIN_WAT, &[libc::SIGTERM]);
    assert_eq!(status.code(), Some(128 + 15), "{status}");
}

/// A trap kills the guest with the signal of its fault, reported as 128 + the signal, and
/// `wasmer` says why on stderr.
#[test]
fn run_wasixv2_reports_a_trap_as_death_by_its_signal() {
    let temp = TempDir::new().unwrap();
    let module_file = temp.path().join("guest.wat");
    let wat = r#"
        (module
          (import "wasixv2" "exit_group" (func $exit_group (param i32)))
          (memory (export "memory") 1)
          (func (export "_start") unreachable))
    "#;
    std::fs::write(&module_file, wat).unwrap();

    let output = wasmer_command()
        .arg("run")
        .arg(&module_file)
        .output()
        .unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(128 + 4), "{stderr}");
    assert!(
        stderr.contains("trapped, killing its process with SIGILL"),
        "{stderr}"
    );
}

// Test that wasmer can run a complex path
#[test]
fn test_wasmer_run_complex_url() {
    let wasm_test_path = fixtures::qjs();
    let wasm_test_path = wasm_test_path.canonicalize().unwrap_or(wasm_test_path);
    let mut wasm_test_path = format!("{}", wasm_test_path.display());
    if wasm_test_path.starts_with(r#"\\?\"#) {
        wasm_test_path = wasm_test_path.replacen(r#"\\?\"#, "", 1);
    }
    #[cfg(target_os = "windows")]
    {
        wasm_test_path = wasm_test_path.replace("D:\\", "D://");
        wasm_test_path = wasm_test_path.replace("C:\\", "C://");
        wasm_test_path = wasm_test_path.replace("c:\\", "c://");
        wasm_test_path = wasm_test_path.replace("\\", "/");
        // wasmer run used to fail on c:\Users\username\wapm_packages\ ...
        assert!(
            wasm_test_path.contains("://"),
            "wasm_test_path path is not complex enough"
        );
    }

    wasmer_command()
        .arg("run")
        .arg(wasm_test_path)
        .arg("--")
        .arg("-q")
        .assert()
        .success();
}

#[test]
fn wasi_runner_on_disk() {
    let assert = wasmer_command()
        .arg("run")
        .arg(fixtures::qjs())
        .arg("--")
        .arg("--eval")
        .arg("console.log('Hello, World!')")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

// See <https://github.com/wasmerio/wasmer/issues/4010> for more.
// The test would be very slow on Windows and macOS
#[cfg_attr(any(target_os = "windows", target_os = "macos"), ignore)]
#[test]
fn wasi_runner_on_disk_mount_using_relative_directory_on_the_host() {
    let temp = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    std::fs::write(temp.path().join("main.py"), "print('Hello, World!')").unwrap();

    let assert = wasmer_command()
        .arg("run")
        .arg(fixtures::python())
        .arg("--volume=.:/app")
        .arg("--")
        .arg("/app/main.py")
        .env("RUST_LOG", &*RUST_LOG)
        .current_dir(temp.path())
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

#[test]
fn wasi_runner_on_disk_with_mounted_directories() {
    let temp = TempDir::new().unwrap();
    std::fs::write(temp.path().join("index.js"), "console.log('Hello, World!')").unwrap();

    let assert = wasmer_command()
        .arg("run")
        .arg(fixtures::qjs())
        .arg(format!("--volume={}:/app", temp.path().display()))
        .arg("--")
        .arg("/app/index.js")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

#[cfg(target_os = "linux")]
#[test]
fn local_package_fs_mounts_work_for_dir_and_webc() {
    let fixture = fixtures::packages().join("fs-mount");
    let temp = TempDir::new().unwrap();
    let webc = temp.path().join("fs-mount-test.webc");

    compile_wasix_source(
        &fixture.join("main.c"),
        &temp.path().join("main.wasm"),
        false,
    );
    std::fs::copy(
        fixture.join("testfile.txt"),
        temp.path().join("testfile.txt"),
    )
    .unwrap();
    std::fs::copy(fixture.join("wasmer.toml"), temp.path().join("wasmer.toml")).unwrap();

    wasmer_command()
        .arg("run")
        .arg(temp.path())
        .env("RUST_LOG", &*RUST_LOG)
        .assert()
        .success();

    wasmer_command()
        .arg("-q")
        .arg("package")
        .arg("build")
        .arg(".")
        .arg("-o")
        .arg(&webc)
        .current_dir(temp.path())
        .assert()
        .success();

    wasmer_command()
        .arg("run")
        .arg(&webc)
        .env("RUST_LOG", &*RUST_LOG)
        .assert()
        .success();
}

#[cfg(target_os = "linux")]
#[test]
fn wasmer_run_wasix_wasm_c_api_guest() {
    let temp = TempDir::new().unwrap();
    let wasm = temp.path().join("wasix-wasm-c-api-smoke.wasm");

    compile_wasix_source(&fixtures::wasix_wasm_c_api_smoke_c(), &wasm, false);

    let run = || {
        wasmer_command()
            .arg("run")
            .arg(&wasm)
            .env("WASMER_CACHE_DIR", temp.path().join("cache"))
            .env(
                "RUST_LOG",
                "wasmer_wasix::runtime::module_cache::filesystem=debug",
            )
            .assert()
            .success()
            .stdout(contains("wasm-c-api ok"))
    };
    // One cache entry each for the guest executable and its nested module.
    run().stderr(contains("Saved to disk").count(2));
    run()
        .stderr(contains("Cache hit!").count(2))
        .stderr(contains("Saved to disk").count(0));
}

#[test]
// The test would be very slow on Windows and macOS
#[cfg_attr(any(target_os = "windows", target_os = "macos"), ignore)]
fn wasi_runner_on_disk_with_mounted_directories_and_webc_volumes() {
    let temp = TempDir::new().unwrap();
    std::fs::write(temp.path().join("main.py"), "print('Hello, World!')").unwrap();

    let assert = wasmer_command()
        .arg("run")
        .arg(fixtures::python())
        .arg(format!("--volume={}:/app", temp.path().display()))
        .arg("--")
        .arg("-B")
        .arg("/app/main.py")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

#[test]
// For some reason the port forwarding does not work on macOS
#[cfg_attr(target_os = "macos", ignore)]
fn wasi_runner_on_disk_with_dependencies() {
    let port = random_port();
    let mut cmd = wasmer_command();
    // The guest's listener is auto-published on the same host port.
    cmd.arg("run")
        .arg("wasmer/hello")
        .arg(format!("--env=SERVER_PORT={port}"))
        .arg("--")
        .arg("--log-level=info")
        .env("RUST_LOG", &*RUST_LOG);
    let mut child = JoinableChild::spawn(cmd);
    child.wait_for_stderr("listening");

    // Make sure we get the page we want
    let html = reqwest::blocking::get(format!("http://localhost:{port}/"))
        .unwrap()
        .text()
        .unwrap();
    assert!(html.contains("<title>wasmer/hello</title>"), "{html}");

    // and make sure our request was logged
    child
        .join()
        .stderr(contains("incoming request: method=GET uri=/"));
}

/// Listens on 127.0.0.1:`port`, prints `listening` to stderr, then answers one connection with
/// `pong`. Exits with 0, or with the number of the step that failed.
fn wasixv2_loopback_server_wat(port: u16) -> String {
    let [high, low] = port.to_be_bytes();
    format!(
        r#"
    (module
      (import "wasixv2" "socket" (func $socket (param i32 i32 i32) (result i32)))
      (import "wasixv2" "bind" (func $bind (param i32 i32 i32) (result i32)))
      (import "wasixv2" "listen" (func $listen (param i32 i32) (result i32)))
      (import "wasixv2" "accept" (func $accept (param i32 i32 i32) (result i32)))
      (import "wasixv2" "write" (func $write (param i32 i32 i32) (result i32)))
      (import "wasixv2" "exit_group" (func $exit_group (param i32)))
      (memory (export "memory") 1)
      ;; sockaddr_in for 127.0.0.1:{port}
      (data (i32.const 16) "\02\00\{high:02x}\{low:02x}\7f\00\00\01\00\00\00\00\00\00\00\00")
      (data (i32.const 32) "listening\n")
      (data (i32.const 48) "pong")
      (func $check (param $v i32) (param $step i32) (result i32)
        (if (i32.lt_s (local.get $v) (i32.const 0))
          (then (call $exit_group (local.get $step)) unreachable))
        (local.get $v))
      (func (export "_start") (local $fd i32)
        (local.set $fd (call $check (call $socket (i32.const 2) (i32.const 1) (i32.const 0)) (i32.const 1)))
        (drop (call $check (call $bind (local.get $fd) (i32.const 16) (i32.const 16)) (i32.const 2)))
        (drop (call $check (call $listen (local.get $fd) (i32.const 1)) (i32.const 3)))
        (drop (call $check (call $write (i32.const 2) (i32.const 32) (i32.const 10)) (i32.const 4)))
        (local.set $fd (call $check (call $accept (local.get $fd) (i32.const 0) (i32.const 0)) (i32.const 5)))
        (drop (call $check (call $write (local.get $fd) (i32.const 48) (i32.const 4)) (i32.const 6)))
        (call $exit_group (i32.const 0))
        unreachable))
"#
    )
}

#[test]
fn run_wasixv2_auto_publishes_a_loopback_listener() {
    let temp = TempDir::new().unwrap();
    let port = random_port();
    let module_file = temp.path().join("server.wat");
    std::fs::write(&module_file, wasixv2_loopback_server_wat(port)).unwrap();

    let mut cmd = wasmer_command();
    cmd.arg("run").arg(&module_file);
    let mut child = JoinableChild::spawn(cmd);
    // `listen` returns once the host listener is up, without `--publish`.
    child.wait_for_stderr("listening");
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(10)))
        .unwrap();
    let mut response = [0; 4];
    stream.read_exact(&mut response).unwrap();
    assert_eq!(&response, b"pong");
    child.join();
}

#[test]
fn webc_v2_packages_run() {
    let webc = integration_webc_path()
        .join("static-web-server-async-1.0.3-5d739d1a-20b7-4edf-8cf4-44e813f96b25.webc");

    wasmer_command()
        .arg("run")
        .arg(webc)
        .arg("--")
        .arg("--help")
        .assert()
        .success()
        .stdout(contains("static-web-server"));
}

#[test]
fn webc_files_on_disk_with_multiple_commands_require_an_entrypoint_flag() {
    let assert = wasmer_command()
        .arg("run")
        .arg("wabt")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    let msg = r#"Unable to determine the package's entrypoint. Please choose one of ["wasm-interp", "wasm-strip", "wasm-validate", "wasm2wat", "wast2json", "wat2wasm"]"#;
    assert.failure().stderr(contains(msg));
}

// The test would be very slow on Windows and macOS
#[cfg_attr(any(target_os = "windows", target_os = "macos"), ignore)]
#[test]
fn wasi_runner_on_disk_with_env_vars() {
    let assert = wasmer_command()
        .arg("run")
        .arg(fixtures::python())
        .arg("--env=SOME_VAR=Hello, World!")
        .arg("--")
        .arg("-B")
        .arg("-c")
        .arg("import os; print(os.environ['SOME_VAR'])")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

#[cfg_attr(
    target_os = "windows",
    ignore = "wasmer/bash packages require wasm exception handling support on Windows"
)]
#[test]
fn issue_3794_unable_to_mount_relative_paths() {
    let temp = TempDir::new().unwrap();
    std::fs::write(temp.path().join("message.txt"), b"Hello, World!").unwrap();

    let assert = wasmer_command()
        .arg("run")
        .arg("wasmer/bash")
        .arg("--entrypoint=bash")
        .arg(format!("--volume={}:./some-dir/", temp.path().display()))
        .arg("--")
        .arg("-c")
        .arg("cat ./some-dir/message.txt")
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

#[test]
fn merged_filesystem_contains_all_files() {
    let assert = wasmer_command()
        .arg("run")
        .arg("--use")
        .arg("wasmer/bash")
        .arg("python/python")
        .arg("--")
        .arg("-c")
        .arg("import this")
        .assert();

    assert
        .success()
        .stdout(contains("Beautiful is better than ugly."));
}

#[test]
fn run_a_wasi_executable() {
    let assert = wasmer_command()
        .arg("run")
        .arg(fixtures::qjs())
        .arg("--")
        .arg("--eval")
        .arg("console.log('Hello, World!')")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

#[test]
fn wasm_file_with_no_abi() {
    let assert = wasmer_command()
        .arg("run")
        .arg(fixtures::fib())
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert.success();
}

#[test]
fn error_if_no_start_function_found() {
    let assert = wasmer_command()
        .arg("run")
        .arg(fixtures::wat_no_start())
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert
        .failure()
        .stderr(contains("The module doesn't export a \"_start\" function"));
}

#[test]
#[cfg_attr(
    any(feature = "v8", target_os = "windows"),
    ignore = "wasmer may not have the 'compile' command with this backend"
)]
fn run_compile_preserves_generic_wasm_start() {
    let files = TempDir::new().unwrap();
    let module = files.path().join("generic.wasm");
    let artifact = files.path().join("generic.wasmu");
    std::fs::write(
        &module,
        wat::parse_str(
            r#"(module
              (global $state (mut i32) (i32.const 0))
              (func $init i32.const 37 global.set $state)
              (start $init)
              (func (export "_start") (result i32) global.get $state))"#,
        )
        .unwrap(),
    )
    .unwrap();
    wasmer_command()
        .arg("compile")
        .arg(&module)
        .arg("--compiler-threads=3")
        .arg("-o")
        .arg(&artifact)
        .assert()
        .success();
    wasmer_command()
        .arg("run")
        .arg(&artifact)
        .assert()
        .success()
        .stdout("37\n");
}

#[test]
#[ignore = "requires source-built startup fixtures via WASIXV2_NATIVE_STARTUP_DIR"]
fn run_compile_native_dynamic_startup() {
    let directory = std::path::PathBuf::from(
        std::env::var_os("WASIXV2_NATIVE_STARTUP_DIR").expect("fixture directory"),
    );
    let files = TempDir::new().unwrap();
    let artifact = files.path().join("native.wasmu");
    wasmer_command()
        .arg("compile")
        .arg(directory.join("main.wasm"))
        .arg("--compiler-threads=3")
        .arg("-o")
        .arg(&artifact)
        .assert()
        .success();
    wasmer_command()
        .arg("run")
        .arg(&artifact)
        .arg("--volume")
        .arg(format!("{}:/", directory.display()))
        .arg("--env=LD_PRELOAD=/startup-preload.so")
        .arg("--env=LD_LIBRARY_PATH=/")
        .assert()
        .success()
        .stdout(contains("native startup PASS:"));
}

#[test]
#[cfg_attr(
    any(feature = "v8", target_os = "windows"),
    ignore = "wasmer may not have the 'compile' command with this backend"
)]
fn run_a_pre_compiled_wasm_file() {
    let temp = TempDir::new().unwrap();
    let dest = temp.path().join("qjs.wasmu");
    let qjs = fixtures::qjs();
    // Make sure it is compiled
    wasmer_command()
        .arg("compile")
        .arg("-o")
        .arg(&dest)
        .arg(&qjs)
        .assert()
        .success();
    assert!(dest.exists());

    // Now we can try to run the compiled artifact
    let assert = wasmer_command()
        .arg("run")
        .arg(&dest)
        .arg("--")
        .arg("--eval")
        .arg("console.log('Hello, World!')")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

#[test]
fn wasmer_run_some_directory() {
    let temp = TempDir::new().unwrap();
    std::fs::copy(fixtures::qjs(), temp.path().join("qjs.wasm")).unwrap();
    std::fs::copy(fixtures::qjs_wasmer_toml(), temp.path().join("wasmer.toml")).unwrap();

    let assert = wasmer_command()
        .arg("run")
        .arg(temp.path())
        .arg("--")
        .arg("--eval")
        .arg("console.log('Hello, World!')")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

#[test]
fn run_quickjs_via_package_name() {
    let assert = wasmer_command()
        .arg("run")
        .arg("saghul/quickjs")
        .arg("--entrypoint=quickjs")
        .arg("--registry=wasmer.io")
        .arg("--")
        .arg("--eval")
        .arg("console.log('Hello, World!')")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

#[test]
fn run_quickjs_via_url() {
    let assert = wasmer_command()
        .arg("run")
        .arg("https://wasmer.io/saghul/quickjs")
        .arg("--entrypoint=quickjs")
        .arg("--")
        .arg("--eval")
        .arg("console.log('Hello, World!')")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

#[test]
fn run_bash_using_coreutils() {
    let assert = wasmer_command()
        .arg("run")
        .arg("wasmer/bash")
        .arg("--entrypoint=bash")
        .arg("--use=wasmer/coreutils")
        .arg("--registry=wasmer.io")
        .arg("--")
        .arg("-c")
        .arg("ls /bin")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    // Note: the resulting filesystem should contain the main command as
    // well as the commands from all the --use packages

    assert
        .success()
        .stdout(contains("arch"))
        .stdout(contains("base32"))
        .stdout(contains("base64"))
        .stdout(contains("basenc"))
        .stdout(contains("basename"))
        .stdout(contains("bash"))
        .stdout(contains("cat"));
}

#[test]
fn run_a_package_that_uses_an_atom_from_a_dependency() {
    let js_script_dir = project_root()
        .join("tests")
        .join("integration")
        .join("cli")
        .join("tests")
        .join("packages")
        .join("js-script");

    let assert = wasmer_command()
        .arg("run")
        .arg(&js_script_dir)
        .arg("--registry=wasmer.io")
        .env("RUST_LOG", &*RUST_LOG)
        .assert();

    assert.success().stdout(contains("Hello, World!"));
}

// The test would be very slow on Windows and macOS
#[cfg_attr(any(target_os = "windows", target_os = "macos"), ignore)]
#[test]
fn local_package_has_write_access_to_its_volumes() {
    let temp = tempfile::tempdir().unwrap();

    std::fs::write(
        temp.path().join("wasmer.toml"),
        r#"
[dependencies]
"python/python" = "*"

[fs]
"/mounted" = "."

[[command]]
name = "run"
module = "python/python:python"
runner = "wasi"

[command.annotations.wasi]
main-args = ["/mounted/script.py"]

        "#,
    )
    .unwrap();

    std::fs::write(
        temp.path().join("script.py"),
        r#"
file = open("/mounted/hello.txt", "w")
file.write("Hello, world!")
        "#,
    )
    .unwrap();

    wasmer_command()
        .arg("run")
        .arg(temp.path())
        .arg("--registry=wasmer.io")
        .env("RUST_LOG", &*RUST_LOG)
        .assert()
        .success();

    let file_contents =
        String::from_utf8(std::fs::read(temp.path().join("hello.txt")).unwrap()).unwrap();
    assert_eq!(file_contents, "Hello, world!");
}

#[cfg(target_os = "linux")]
#[test]
fn shared_fd_closes_the_host_file_only_after_the_last_fd_is_closed() {
    let fixture = fixtures::packages().join("shared-fd");
    let temp = TempDir::new().unwrap();
    let wasm = temp.path().join("main.wasm");
    let combined_log = temp.path().join("combined.log");
    let output_path = temp.path().join("output");

    compile_wasix_source(&fixture.join("main.c"), &wasm, false);

    let mut cmd = wasmer_command();
    cmd.arg("run")
        .arg(&wasm)
        .arg("--volume")
        .arg(".")
        .current_dir(temp.path());

    let (status, combined_output) = run_with_combined_output(&mut cmd, &combined_log);
    assert!(status.success(), "{combined_output}");

    // "parent 1" is written after the child closed both its descriptors: a host file closed
    // with the first descriptor instead of the last would have lost it. (The legacy runtime's
    // `virtual_fs` trace of the host close, which this test also checked, does not exist on
    // the WASIX v2 kernel.)
    let output = std::fs::read_to_string(&output_path).unwrap();
    for expected in ["parent 1", "parent 2", "child 1", "child 2"] {
        assert!(
            output.contains(expected),
            "missing `{expected}` in output file:\n{output}"
        );
    }
    let closing_marker = combined_output.find("closing last fd").unwrap();
    let closed_marker = combined_output.find("last fd closed").unwrap();
    assert!(closing_marker < closed_marker, "{combined_output}");
}

fn project_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .unwrap()
}

/// A helper that wraps [`Child`] to make sure it gets terminated
/// when it is no longer needed.
struct JoinableChild {
    command: Command,
    child: Option<Child>,
}

impl JoinableChild {
    fn spawn(mut cmd: Command) -> Self {
        let child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();

        JoinableChild {
            child: Some(child),
            command: cmd,
        }
    }

    /// Keep reading lines from the child's stderr until a line containing the
    /// desired text is found.
    fn wait_for_stderr(&mut self, text: &str) -> String {
        let stderr = self
            .child
            .as_mut()
            .and_then(|child| child.stderr.as_mut())
            .unwrap();

        wait_for(text, stderr)
    }

    /// Kill the underlying [`Child`] and get an [`Assert`] we
    /// can use to check it.
    fn join(mut self) -> Assert {
        let mut child = self.child.take().unwrap();
        child.kill().unwrap();
        child.wait_with_output().unwrap().assert()
    }
}

fn wait_for(text: &str, reader: &mut dyn Read) -> String {
    let mut all_output = String::new();

    loop {
        let line = read_line(reader).unwrap();

        if line.is_empty() {
            eprintln!("=== All Output === ");
            eprintln!("{all_output}");
            panic!("EOF before \"{text}\" was found");
        }

        let found = line.contains(text);
        all_output.push_str(&line);

        if found {
            return all_output;
        }
    }
}

fn read_line(reader: &mut dyn Read) -> Result<String, std::io::Error> {
    let mut line = Vec::new();

    while !line.ends_with(b"\n") {
        let mut buffer = [0_u8];
        match reader.read_exact(&mut buffer) {
            Ok(_) => {
                line.push(buffer[0]);
            }
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
    }

    let line = String::from_utf8(line).map_err(std::io::Error::other)?;
    Ok(line)
}

/// Copies the package fixture `packages/<name>` into a temporary directory, compiling its
/// `main.c` to the `main.wasm` its `wasmer.toml` refers to.
#[cfg(target_os = "linux")]
fn stage_package_fixture(name: &str) -> TempDir {
    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else if entry.file_name() != "main.c" {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    let fixture = fixtures::packages().join(name);
    let temp = TempDir::new().unwrap();
    copy_dir(&fixture, temp.path());
    compile_wasix_source(
        &fixture.join("main.c"),
        &temp.path().join("main.wasm"),
        false,
    );
    temp
}

#[cfg(target_os = "linux")]
fn compile_wasix_source(source: &Path, output: &Path, use_eh: bool) {
    let output = Command::new("wasixcc")
        .arg(source)
        .arg("-o")
        .arg(output)
        .env("WASIXCC_WASM_EXCEPTIONS", if use_eh { "yes" } else { "no" })
        .output()
        .expect("these tests build their guests with `wasixcc`, which must be on PATH");

    assert!(
        output.status.success(),
        "failed to compile {}:\nstdout:\n{}\nstderr:\n{}",
        source.display(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn run_with_combined_output(cmd: &mut Command, log_path: &Path) -> (ExitStatus, String) {
    let stdout = File::create(log_path).unwrap();
    let stderr = stdout.try_clone().unwrap();
    let status = cmd
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .status()
        .unwrap();
    let output = std::fs::read_to_string(log_path).unwrap();
    (status, output)
}

impl Drop for JoinableChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            eprintln!("==== WARNING: Child was dropped before being joined ====");
            eprintln!("Command: {:?}", self.command);

            let _ = child.kill();

            if let Some(mut stderr) = child.stderr.take() {
                let mut buffer = String::new();
                if stderr.read_to_string(&mut buffer).is_ok() {
                    eprintln!("---- STDERR ----");
                    eprintln!("{buffer}");
                }
            }

            if let Some(mut stdout) = child.stdout.take() {
                let mut buffer = String::new();
                if stdout.read_to_string(&mut buffer).is_ok() {
                    eprintln!("---- STDOUT ----");
                    eprintln!("{buffer}");
                }
            }

            if !std::thread::panicking() {
                panic!("Child was dropped before being joined");
            }
        }
    }
}

fn random_port() -> u16 {
    rand::rng().random_range(10_000_u16..u16::MAX)
}
