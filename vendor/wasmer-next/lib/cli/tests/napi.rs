//! `wasmer run` gives N-API to the programs that import it, with no option: a module, plain
//! or WASIX, and a package one of whose commands runs such a module.
#![cfg(feature = "napi-v8")]

use std::path::Path;

use assert_cmd::{Command, cargo::cargo_bin_cmd};
use tempfile::TempDir;

/// Imports N-API and exits with 7, without a call to it.
const EXITS: &str = r#"(module
  (import "wasixv2" "exit_group" (func $exit_group (param i32)))
  (import "napi" "napi_get_undefined" (func (param i32 i32) (result i32)))
  (memory (export "memory") 1)
  (func (export "_start") (call $exit_group (i32.const 7)) unreachable))"#;

/// `wasmer run`, on a cache of its own in `state`.
fn run(state: &Path) -> Command {
    let mut command = cargo_bin_cmd!("wasmer");
    command.env("WASMER_DIR", state).arg("run");
    command
}

#[test]
fn a_plain_module_that_imports_napi_gets_it() {
    let dir = TempDir::new().unwrap();
    let module = dir.path().join("plain.wat");
    let plain = r#"(module
      (import "napi" "napi_get_undefined" (func (param i32 i32) (result i32)))
      (memory (export "memory") 1)
      (func (export "answer") (result i32) (i32.const 42)))"#;
    std::fs::write(&module, plain).unwrap();

    run(dir.path())
        .args(["--invoke", "answer"])
        .arg(&module)
        .assert()
        .success()
        .stdout("42\n");
}

#[test]
fn a_wasix_module_that_imports_napi_gets_it() {
    let dir = TempDir::new().unwrap();
    let module = dir.path().join("exits.wat");
    std::fs::write(&module, EXITS).unwrap();

    run(dir.path()).arg(&module).assert().code(7);
}

#[test]
fn a_package_whose_command_imports_napi_gets_it() {
    let dir = TempDir::new().unwrap();
    let package = dir.path().join("package");
    std::fs::create_dir(&package).unwrap();
    let manifest = r#"
[package]
name = "local/exits"
version = "0.1.0"
description = "Imports N-API"
entrypoint = "exits"

[[module]]
name = "exits"
source = "exits.wasm"

[[command]]
name = "exits"
module = "exits"
"#;
    std::fs::write(package.join("wasmer.toml"), manifest).unwrap();
    let wasm = wasmer::wat2wasm(EXITS.as_bytes()).unwrap();
    std::fs::write(package.join("exits.wasm"), wasm).unwrap();

    run(dir.path()).arg(&package).assert().code(7);
}
