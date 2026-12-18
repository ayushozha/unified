//! The declarative description of what a jailed worker may do.

use std::path::{Path, PathBuf};

/// How the worker may use the network after the jail is applied.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum NetworkMode {
    /// No new sockets of any family. `socket` fails with `EACCES`.
    /// `socketpair(AF_UNIX)` stays available because it cannot reach anything
    /// outside the process. Inherited descriptors keep working.
    #[default]
    None,
    /// Only `AF_UNIX` sockets. Note: before Landlock ABI 6, connecting to an
    /// existing named UNIX socket is not mediated by Landlock.
    UnixOnly,
    /// `AF_UNIX`, `AF_INET` and `AF_INET6` sockets. Port lists are enforced by
    /// Landlock ABI 4 or newer (Linux 6.7+). An empty list means "no port".
    Tcp {
        /// TCP ports the worker may bind to.
        bind: Vec<u16>,
        /// TCP ports the worker may connect to.
        connect: Vec<u16>,
    },
}

/// What happens when the kernel cannot provide a requested protection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Enforcement {
    /// Refuse to start unless every requested protection is in force.
    #[default]
    Strict,
    /// Apply what the kernel supports and report the rest as warnings.
    BestEffort,
}

/// What seccomp does when the worker makes a system call that is not listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ViolationAction {
    /// End the whole process with `SIGSYS` (`SECCOMP_RET_KILL_PROCESS`).
    #[default]
    KillProcess,
    /// Fail the call with this errno (for debugging only).
    Errno(u16),
    /// Allow the call but ask the kernel to log it (`SECCOMP_RET_LOG`).
    /// Use this to profile a new workload. It does not block anything.
    Log,
}

/// A complete outer jail description. Build it with [`OuterJailPolicy::new`]
/// and the `with_*` methods, then pass it to [`crate::apply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OuterJailPolicy {
    pub(crate) read_only: Vec<PathBuf>,
    pub(crate) read_write: Vec<PathBuf>,
    pub(crate) network: NetworkMode,
    pub(crate) enforcement: Enforcement,
    pub(crate) violation: ViolationAction,
    pub(crate) allow_proc_self: bool,
    pub(crate) deny_write_execute: bool,
    pub(crate) require_single_thread: bool,
}

impl Default for OuterJailPolicy {
    fn default() -> Self {
        Self::new()
    }
}

impl OuterJailPolicy {
    /// The tightest policy: no file access, no network, strict enforcement,
    /// kill on violation, W^X mappings, `/proc/self` readable, one thread.
    pub fn new() -> Self {
        Self {
            read_only: Vec::new(),
            read_write: Vec::new(),
            network: NetworkMode::None,
            enforcement: Enforcement::Strict,
            violation: ViolationAction::KillProcess,
            allow_proc_self: true,
            deny_write_execute: true,
            require_single_thread: true,
        }
    }

    /// Allow reading files and listing directories beneath `path`.
    pub fn with_read_only(mut self, path: impl Into<PathBuf>) -> Self {
        self.read_only.push(path.into());
        self
    }

    /// Allow reading, writing, creating, renaming and removing files and
    /// directories beneath `path`. Never grants execution.
    pub fn with_read_write(mut self, path: impl Into<PathBuf>) -> Self {
        self.read_write.push(path.into());
        self
    }

    /// Select the network mode.
    pub fn with_network(mut self, network: NetworkMode) -> Self {
        self.network = network;
        self
    }

    /// Select strict or best-effort enforcement.
    pub fn with_enforcement(mut self, enforcement: Enforcement) -> Self {
        self.enforcement = enforcement;
        self
    }

    /// Select the action for unlisted system calls.
    pub fn with_violation_action(mut self, violation: ViolationAction) -> Self {
        self.violation = violation;
        self
    }

    /// Allow or deny reading `/proc/self` (needed by Linux dirty-page rewind).
    pub fn with_proc_self(mut self, allow: bool) -> Self {
        self.allow_proc_self = allow;
        self
    }

    /// Refuse mappings that are writable and executable at the same time.
    pub fn with_deny_write_execute(mut self, deny: bool) -> Self {
        self.deny_write_execute = deny;
        self
    }

    /// Require that the calling process has exactly one thread. Landlock only
    /// restricts the calling thread and threads created after it, so turning
    /// this off is only safe when other threads cannot run untrusted code.
    pub fn with_require_single_thread(mut self, require: bool) -> Self {
        self.require_single_thread = require;
        self
    }

    /// Read-only path list.
    pub fn read_only(&self) -> &[PathBuf] {
        &self.read_only
    }

    /// Read-write path list.
    pub fn read_write(&self) -> &[PathBuf] {
        &self.read_write
    }

    /// Network mode.
    pub fn network(&self) -> &NetworkMode {
        &self.network
    }

    /// Enforcement mode.
    pub fn enforcement(&self) -> Enforcement {
        self.enforcement
    }

    /// Violation action.
    pub fn violation(&self) -> ViolationAction {
        self.violation
    }

    /// Whether `/proc/self` is readable.
    pub fn allow_proc_self(&self) -> bool {
        self.allow_proc_self
    }

    /// Whether W^X mappings are enforced.
    pub fn deny_write_execute(&self) -> bool {
        self.deny_write_execute
    }

    /// Whether a single thread is required.
    pub fn require_single_thread(&self) -> bool {
        self.require_single_thread
    }

    /// Check the policy without touching the kernel.
    pub fn validate(&self) -> Result<(), crate::JailError> {
        let check = |path: &Path| {
            if !path.is_absolute() {
                return Err(crate::JailError::InvalidPolicy(format!(
                    "path must be absolute: {}",
                    path.display()
                )));
            }
            if path.as_os_str().as_encoded_bytes().contains(&0) {
                return Err(crate::JailError::InvalidPolicy("path contains a NUL byte".into()));
            }
            Ok(())
        };
        for path in self.read_only.iter().chain(&self.read_write) {
            check(path)?;
        }
        if let ViolationAction::Errno(errno) = self.violation
            && (errno == 0 || errno > 4095)
        {
            return Err(crate::JailError::InvalidPolicy(format!(
                "errno must be in 1..=4095, got {errno}"
            )));
        }
        Ok(())
    }
}
