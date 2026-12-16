#[cfg(unix)]
use wasmer_integration_tests_cli::{
    assert_closed_stdout_exit, output_with_closed_stdout, wasmer_command,
};

/// See <https://github.com/wasmerio/wasmer/issues/6279>.
#[cfg(unix)]
#[test]
fn inspect_exits_141_when_stdout_reader_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    let module = dir.path().join("empty.wat");
    std::fs::write(&module, "(module)\n").unwrap();

    let mut inspect = wasmer_command();
    inspect.arg("inspect").arg(&module);
    let normal = inspect.output().unwrap();
    assert!(normal.status.success(), "{normal:?}");
    assert!(!normal.stdout.is_empty(), "{normal:?}");

    let output = output_with_closed_stdout(&mut inspect);
    assert_closed_stdout_exit(&output, 128 + libc::SIGPIPE);
}
