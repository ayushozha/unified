use anyhow::bail;
use std::path::Path;
use std::process::Command;

use crate::assets::get_wasmer_path;

pub const DEFAULT_WASMER_REGISTRY: &str = "https://registry.wasmer.io/graphql";

pub fn wasmer_command() -> Command {
    let mut cmd = Command::new(get_wasmer_path());
    set_default_wasmer_registry(&mut cmd);
    cmd
}

/// Runs a command with stdout on a pipe whose reader has already closed.
#[cfg(unix)]
pub fn output_with_closed_stdout(cmd: &mut Command) -> std::process::Output {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    cmd.stdout(writer).output().unwrap()
}

/// Asserts a quiet exit with the shell status for SIGPIPE.
#[cfg(unix)]
#[track_caller]
pub fn assert_closed_stdout_exit(output: &std::process::Output, expected_code: i32) {
    use std::os::unix::process::ExitStatusExt;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.signal(), None, "{output:?}");
    assert_eq!(output.status.code(), Some(expected_code), "{stderr}");
    assert!(output.stderr.is_empty(), "unexpected stderr:\n{stderr}");
}

pub fn set_default_wasmer_registry(cmd: &mut Command) {
    cmd.env(
        "WASMER_REGISTRY",
        std::env::var("DEFAULT_WASMER_REGISTRY").unwrap_or(DEFAULT_WASMER_REGISTRY.to_string()),
    );
}

#[derive(Debug, Copy, Clone)]
pub enum Compiler {
    Cranelift,
    LLVM,
    Singlepass,
}

impl Compiler {
    pub const fn to_flag(self) -> &'static str {
        match self {
            Compiler::Cranelift => "--cranelift",
            Compiler::LLVM => "--llvm",
            Compiler::Singlepass => "--singlepass",
        }
    }
}

pub fn run_code(
    operating_dir: &Path,
    executable_path: &Path,
    args: &[String],
    stderr: bool,
) -> anyhow::Result<String> {
    let output = Command::new(executable_path.canonicalize()?)
        .current_dir(operating_dir)
        .args(args)
        .output()?;

    if !output.status.success() && !stderr {
        bail!(
            "running executable failed: stdout: {}\n\nstderr: {}",
            std::str::from_utf8(&output.stdout)
                .expect("stdout is not utf8! need to handle arbitrary bytes"),
            std::str::from_utf8(&output.stderr)
                .expect("stderr is not utf8! need to handle arbitrary bytes")
        );
    }
    let output = std::str::from_utf8(if stderr {
        &output.stderr
    } else {
        &output.stdout
    })
    .expect("output from running executable is not utf-8");

    Ok(output.to_owned())
}
