//! The shared native host-terminal policy used by `wasmer run`.

pub(super) use wasmer_sdk::wasix::terminal::{HostTerminal, resume, suspend};
