//! The CLI's own stdout. Rust ignores SIGPIPE so the guest I/O path can handle it itself.
//! Use `exit_if_closed` for fallible CLI stdout writes. While a guest is live, drop host
//! stdout output on a broken pipe so the guest can keep running.

use std::{
    fmt,
    io::{self, Write},
};

/// What a shell reports for a death by SIGPIPE, and what `wasmer run` reports for a guest's.
#[cfg(unix)]
const CLOSED_STATUS: i32 = 128 + libc::SIGPIPE;
#[cfg(not(unix))]
const CLOSED_STATUS: i32 = 1;

/// Prints to stdout, exiting quietly if the reader is gone.
pub(crate) fn print(args: fmt::Arguments<'_>) {
    if let Err(err) = io::stdout().write_fmt(args) {
        exit_if_closed(&err);
        panic!("failed printing to stdout: {err}");
    }
}

/// Exits quietly if a stdout write failed because its reader is gone.
pub(crate) fn exit_if_closed(err: &io::Error) {
    if err.kind() == io::ErrorKind::BrokenPipe {
        std::process::exit(CLOSED_STATUS);
    }
}

macro_rules! out {
    ($($arg:tt)*) => { $crate::stdout::print(format_args!($($arg)*)) };
}

macro_rules! outln {
    () => { $crate::stdout::print(format_args!("\n")) };
    ($($arg:tt)*) => { $crate::stdout::print(format_args!("{}\n", format_args!($($arg)*))) };
}
