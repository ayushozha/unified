//! # wasmer-outer-jail
//!
//! An opt-in, unprivileged outer jail for Linux processes that run Wasm
//! guests. The Wasm sandbox is the first wall. This crate adds a second one
//! for the case where a runtime or host-function bug lets a guest run native
//! code: the worker process can no longer start programs, read files outside
//! its allowed directories, open sockets it was not granted, `ptrace`, mount,
//! load kernel modules and so on.
//!
//! It combines three kernel features, applied once at startup and in this
//! order:
//!
//! 1. `prctl(PR_SET_NO_NEW_PRIVS, 1)`: no privilege gain through set-user-ID
//!    programs, and a requirement for unprivileged seccomp and Landlock.
//! 2. **Landlock**: path-based file access control (and TCP port control on
//!    ABI 4+). The kernel ABI is probed; strict mode refuses to start when a
//!    requested protection is missing, best-effort mode records a warning.
//! 3. **seccomp-bpf**: an allowlist of about 140 system calls with argument
//!    checks. Unlisted calls end the process with `SIGSYS` by default.
//!
//! ```no_run
//! use wasmer_outer_jail::{apply, OuterJailPolicy, NetworkMode};
//!
//! let policy = OuterJailPolicy::new()
//!     .with_read_only("/opt/fixtures")
//!     .with_read_write("/tmp/worker-scratch")
//!     .with_network(NetworkMode::None);
//! match apply(&policy) {
//!     Ok(report) => eprintln!("jailed: Landlock ABI {}", report.landlock_abi),
//!     Err(error) => {
//!         eprintln!("refusing to run unjailed: {error}");
//!         std::process::exit(1);
//!     }
//! }
//! ```
//!
//! On targets other than Linux x86-64 and AArch64 the policy and BPF builder
//! still compile (and are unit tested), but [`apply`] returns
//! [`JailError::Unsupported`] so a caller can never believe it is jailed when
//! it is not.

#![deny(missing_docs)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod landlock;
mod policy;
pub mod seccomp;
pub mod syscalls;

#[cfg(target_os = "linux")]
mod linux;

pub use policy::{Enforcement, NetworkMode, OuterJailPolicy, ViolationAction};
pub use seccomp::{Arch, SockFilter, build_program, evaluate};

use std::fmt;
use std::path::PathBuf;

/// Why a jail could not be applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JailError {
    /// The target OS or CPU has no supported jail.
    Unsupported {
        /// `std::env::consts::OS` / `ARCH` of the build.
        target: String,
    },
    /// The policy itself is invalid.
    InvalidPolicy(String),
    /// More than one thread exists, so Landlock could not cover them all.
    MultipleThreads(usize),
    /// The thread count could not be read from `/proc/self/task`.
    ThreadCountUnknown(i32),
    /// Landlock is not built into or not enabled in the running kernel.
    LandlockUnavailable,
    /// The kernel's Landlock ABI is too old for a requested protection.
    LandlockAbiTooOld {
        /// ABI needed.
        needed: u32,
        /// ABI found.
        found: u32,
    },
    /// A policy path could not be opened.
    PathUnavailable {
        /// The path.
        path: PathBuf,
        /// The errno from `open(O_PATH)`.
        errno: i32,
    },
    /// The seccomp program would exceed the kernel limit.
    ProgramTooLarge(usize),
    /// A system call failed.
    Syscall {
        /// The call that failed.
        call: &'static str,
        /// Its errno.
        errno: i32,
    },
}

impl fmt::Display for JailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported { target } => write!(
                f,
                "the outer jail is only available on Linux x86-64 and AArch64, not {target}"
            ),
            Self::InvalidPolicy(msg) => write!(f, "invalid outer jail policy: {msg}"),
            Self::MultipleThreads(n) => write!(
                f,
                "the outer jail must be applied before other threads start ({n} threads running)"
            ),
            Self::ThreadCountUnknown(errno) => write!(f, "cannot count threads in /proc/self/task (errno {errno})"),
            Self::LandlockUnavailable => write!(
                f,
                "Landlock is not available in this kernel; strict mode refuses to start"
            ),
            Self::LandlockAbiTooOld { needed, found } => {
                write!(f, "Landlock ABI {needed} is required, kernel provides ABI {found}")
            }
            Self::PathUnavailable { path, errno } => {
                write!(f, "cannot open jail path {} (errno {errno})", path.display())
            }
            Self::ProgramTooLarge(n) => write!(f, "seccomp program has {n} instructions, above the kernel limit"),
            Self::Syscall { call, errno } => write!(f, "{call} failed with errno {errno}"),
        }
    }
}

impl std::error::Error for JailError {}

/// What was actually enforced.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JailReport {
    /// Landlock ABI reported by the kernel (0 when unavailable).
    pub landlock_abi: u32,
    /// Whether a Landlock domain now restricts this process.
    pub landlock_enforced: bool,
    /// Whether `PR_SET_NO_NEW_PRIVS` is set.
    pub no_new_privs: bool,
    /// Whether the seccomp filter is installed on every thread.
    pub seccomp_installed: bool,
    /// Number of BPF instructions in the installed filter.
    pub seccomp_instructions: usize,
    /// Requested protections that are not enforced (best-effort only).
    pub warnings: Vec<String>,
    /// Time spent in [`apply`], in nanoseconds.
    pub setup_ns: u64,
}

/// Apply `policy` to the calling process. Call it once, at startup, before
/// any other thread exists and before any untrusted code runs. The jail
/// cannot be removed afterwards.
#[cfg(target_os = "linux")]
pub fn apply(policy: &OuterJailPolicy) -> Result<JailReport, JailError> {
    linux::apply(policy)
}

/// On this target the jail is not available: always returns
/// [`JailError::Unsupported`] after validating the policy.
#[cfg(not(target_os = "linux"))]
pub fn apply(policy: &OuterJailPolicy) -> Result<JailReport, JailError> {
    policy.validate()?;
    Err(JailError::Unsupported {
        target: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
    })
}

/// Probe the running kernel's Landlock ABI without changing anything.
/// Returns 0 when Landlock is unavailable or the target is not Linux.
pub fn landlock_abi() -> Result<u32, JailError> {
    #[cfg(target_os = "linux")]
    {
        landlock::sys::abi()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(0)
    }
}

#[cfg(test)]
mod tests;
