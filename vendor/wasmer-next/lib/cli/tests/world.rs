#![cfg(feature = "cranelift")]

use assert_cmd::cargo::cargo_bin_cmd;
use serde_json::Value;
use std::{fs, path::PathBuf};

fn guest() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../sdk/world/tests/fixtures/episode.wat")
}

fn cmd(op: &str) -> assert_cmd::Command {
    let mut cmd = cargo_bin_cmd!("wasmer");
    cmd.args(["world", op]).arg(guest());
    cmd
}

fn json(cmd: &mut assert_cmd::Command) -> Value {
    serde_json::from_slice(&cmd.assert().success().get_output().stdout).unwrap()
}

#[test]
fn snapshot_never_overwrites_and_exec_restores_state() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.wchk");
    let state = json(
        cmd("snapshot")
            .arg(&path)
            .args(["--seed", "6", "--action", "1"]),
    );
    assert_eq!(state["step"], 1);
    let saved = fs::read(&path).unwrap();
    cmd("create").arg(&path).assert().failure();
    assert_eq!(fs::read(&path).unwrap(), saved);
    assert_eq!(json(cmd("inspect").arg(&path)), state);
    let next = json(cmd("exec").args(["--action", "2", "--restore"]).arg(&path));
    assert_eq!(next["step"], 2);
    assert_eq!(next["observation"], 9);
    assert_eq!(next["terminated"], true);
    cmd("exec")
        .args(["--action", "1", "--seed", "0", "--restore"])
        .arg(&path)
        .assert()
        .failure();
    fs::write(&path, b"broken").unwrap();
    cmd("inspect").arg(path).assert().failure();
}

#[test]
fn bench_validates_outputs_and_guards_invalid_counts_and_guest_failures() {
    let stats = json(cmd("bench").args(["--iterations", "17", "--action", "3"]));
    assert_eq!(stats["verified"], 17);
    assert_eq!(stats["result"]["truncated"], true);
    let times = &stats["rewind_step_ns"];
    assert!(times["p99_99"].as_u64().unwrap() >= times["p50"].as_u64().unwrap());
    cmd("bench")
        .args(["--iterations", "0", "--action", "1"])
        .assert()
        .failure();
    cmd("exec").args(["--action", "-1"]).assert().failure();
    cmd("exec")
        .args(["--fuel", "1", "--action", "1"])
        .assert()
        .failure();
}

#[test]
fn offline_parity_returns_json_and_a_nonzero_status_on_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let cases = dir.path().join("cases.jsonl");
    let row = r#"{"seed":4,"initial":4,"steps":[{"action":1,"observation":5,"reward":1,"terminated":false,"truncated":false}]}"#;
    fs::write(&cases, row).unwrap();
    assert_eq!(json(cmd("verify-parity").arg(&cases))["matched"], 1);
    fs::write(&cases, row.replace("\"reward\":1", "\"reward\":2")).unwrap();
    cmd("verify-parity")
        .arg(cases)
        .assert()
        .failure()
        .stdout(predicates::str::contains("\"field\":\"reward\""));
}
