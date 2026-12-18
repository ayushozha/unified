//! Landlock rule planning (portable) and enforcement (Linux only).
//!
//! The access-right table follows the kernel's `include/uapi/linux/landlock.h`
//! and the ABI history in the kernel documentation:
//! ABI 1 (5.13) file rights, ABI 2 (5.19) `REFER`, ABI 3 (6.2) `TRUNCATE`,
//! ABI 4 (6.7) TCP bind/connect, ABI 5 (6.10) `IOCTL_DEV`,
//! ABI 6 (6.12) scoping of abstract UNIX sockets and signals.

use crate::JailError;
use crate::policy::{Enforcement, NetworkMode, OuterJailPolicy};
use std::path::PathBuf;

/// `LANDLOCK_ACCESS_FS_*` bits.
pub mod fs {
    /// Execute a file.
    pub const EXECUTE: u64 = 1 << 0;
    /// Open a file for writing.
    pub const WRITE_FILE: u64 = 1 << 1;
    /// Open a file for reading.
    pub const READ_FILE: u64 = 1 << 2;
    /// List a directory.
    pub const READ_DIR: u64 = 1 << 3;
    /// Remove an empty directory.
    pub const REMOVE_DIR: u64 = 1 << 4;
    /// Unlink a file.
    pub const REMOVE_FILE: u64 = 1 << 5;
    /// Create a character device.
    pub const MAKE_CHAR: u64 = 1 << 6;
    /// Create a directory.
    pub const MAKE_DIR: u64 = 1 << 7;
    /// Create a regular file.
    pub const MAKE_REG: u64 = 1 << 8;
    /// Create a UNIX socket file.
    pub const MAKE_SOCK: u64 = 1 << 9;
    /// Create a FIFO.
    pub const MAKE_FIFO: u64 = 1 << 10;
    /// Create a block device.
    pub const MAKE_BLOCK: u64 = 1 << 11;
    /// Create a symbolic link.
    pub const MAKE_SYM: u64 = 1 << 12;
    /// Link or rename a file into another directory (ABI 2).
    pub const REFER: u64 = 1 << 13;
    /// Truncate a file (ABI 3).
    pub const TRUNCATE: u64 = 1 << 14;
    /// `ioctl` on a device file (ABI 5).
    pub const IOCTL_DEV: u64 = 1 << 15;
    /// Rights that apply to a regular file (not a directory).
    pub const FILE_ONLY: u64 = EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE | IOCTL_DEV;
}

/// `LANDLOCK_ACCESS_NET_*` bits (ABI 4).
pub mod net {
    /// Bind a TCP socket to a port.
    pub const BIND_TCP: u64 = 1 << 0;
    /// Connect a TCP socket to a port.
    pub const CONNECT_TCP: u64 = 1 << 1;
}

/// `LANDLOCK_SCOPE_*` bits (ABI 6).
pub mod scope {
    /// Block connections to abstract UNIX sockets outside the domain.
    pub const ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
    /// Block signals to processes outside the domain.
    pub const SIGNAL: u64 = 1 << 1;
}

/// File-system rights the kernel knows for a given ABI version.
pub fn handled_fs_for_abi(abi: u32) -> u64 {
    match abi {
        0 => 0,
        1 => (1 << 13) - 1,
        2 => (1 << 14) - 1,
        3 | 4 => (1 << 15) - 1,
        _ => (1 << 16) - 1,
    }
}

/// One `path_beneath` rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathRule {
    /// Directory or file the rule is attached to.
    pub path: PathBuf,
    /// Rights granted beneath it, before trimming for non-directories.
    pub access: u64,
}

/// The rules the kernel will be asked to enforce for one ABI version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LandlockPlan {
    /// The ABI the plan was computed for (0 means Landlock is unavailable).
    pub abi: u32,
    /// `handled_access_fs` for the ruleset.
    pub handled_fs: u64,
    /// `handled_access_net` for the ruleset.
    pub handled_net: u64,
    /// `scoped` for the ruleset.
    pub scoped: u64,
    /// Path rules in order.
    pub paths: Vec<PathRule>,
    /// `(port, rights)` TCP rules.
    pub ports: Vec<(u16, u64)>,
    /// Protections that were requested but cannot be enforced.
    pub warnings: Vec<String>,
}

/// Rights granted beneath a read-only path.
pub const READ_ONLY_ACCESS: u64 = fs::READ_FILE | fs::READ_DIR;

/// Rights granted beneath a read-write path. Never `EXECUTE`, never device,
/// FIFO or symbolic link creation.
pub const READ_WRITE_ACCESS: u64 = fs::READ_FILE
    | fs::READ_DIR
    | fs::WRITE_FILE
    | fs::REMOVE_DIR
    | fs::REMOVE_FILE
    | fs::MAKE_DIR
    | fs::MAKE_REG
    | fs::REFER
    | fs::TRUNCATE;

/// Compute the Landlock plan for `policy` on a kernel with ABI `abi`.
///
/// In strict mode a missing feature is an error. In best-effort mode it is a
/// warning and the plan keeps what the kernel supports.
pub fn plan(policy: &OuterJailPolicy, abi: u32) -> Result<LandlockPlan, JailError> {
    let strict = policy.enforcement == Enforcement::Strict;
    let mut warnings = Vec::new();
    if abi == 0 {
        if strict {
            return Err(JailError::LandlockUnavailable);
        }
        warnings.push("Landlock is unavailable; file system and TCP rules are not enforced".into());
    }
    let handled_fs = handled_fs_for_abi(abi);
    let rw_access = READ_WRITE_ACCESS
        | if policy.network == NetworkMode::UnixOnly {
            fs::MAKE_SOCK
        } else {
            0
        };
    let mut paths = Vec::new();
    for path in &policy.read_only {
        paths.push(PathRule {
            path: path.clone(),
            access: READ_ONLY_ACCESS & handled_fs,
        });
    }
    for path in &policy.read_write {
        paths.push(PathRule {
            path: path.clone(),
            access: rw_access & handled_fs,
        });
    }
    if policy.allow_proc_self {
        paths.push(PathRule {
            path: PathBuf::from("/proc/self"),
            access: READ_ONLY_ACCESS & handled_fs,
        });
    }
    if abi == 2 || abi == 1 {
        warnings.push(format!(
            "Landlock ABI {abi} cannot restrict truncate(2); seccomp returns EPERM for truncate by path"
        ));
    }
    let mut handled_net = 0;
    let mut ports = Vec::new();
    if abi >= 4 {
        handled_net = net::BIND_TCP | net::CONNECT_TCP;
        if let NetworkMode::Tcp { bind, connect } = &policy.network {
            for port in bind {
                ports.push((*port, net::BIND_TCP));
            }
            for port in connect {
                ports.push((*port, net::CONNECT_TCP));
            }
        }
    } else if matches!(policy.network, NetworkMode::Tcp { .. }) {
        if strict {
            return Err(JailError::LandlockAbiTooOld { needed: 4, found: abi });
        }
        warnings.push(format!(
            "TCP port limits need Landlock ABI 4; ABI {abi} allows any TCP port once sockets are allowed"
        ));
    }
    let scoped = if abi >= 6 {
        scope::ABSTRACT_UNIX_SOCKET | scope::SIGNAL
    } else {
        0
    };
    if abi < 6 && policy.network != NetworkMode::None {
        warnings.push(format!(
            "Landlock ABI {abi} does not scope UNIX socket connections; named sockets reachable by DAC stay reachable"
        ));
    }
    Ok(LandlockPlan {
        abi,
        handled_fs,
        handled_net,
        scoped,
        paths,
        ports,
        warnings,
    })
}

#[cfg(target_os = "linux")]
pub(crate) mod sys {
    //! Raw Landlock system calls.

    use super::{LandlockPlan, fs};
    use crate::JailError;
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
    const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
    const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1 << 0;
    const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;
    const LANDLOCK_RULE_NET_PORT: u32 = 2;

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }

    #[repr(C, packed)]
    struct PathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    #[repr(C, packed)]
    struct NetPortAttr {
        allowed_access: u64,
        port: u64,
    }

    fn errno() -> i32 {
        std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
    }

    /// Return the kernel's Landlock ABI, or `Ok(0)` when Landlock is not
    /// built in (`ENOSYS`) or disabled at boot (`EOPNOTSUPP`).
    pub fn abi() -> Result<u32, JailError> {
        // SAFETY: NULL attribute with size 0 and the VERSION flag is the
        // documented way to query the ABI; no memory is read or written.
        let ret = unsafe {
            libc::syscall(
                SYS_LANDLOCK_CREATE_RULESET,
                std::ptr::null::<RulesetAttr>(),
                0usize,
                LANDLOCK_CREATE_RULESET_VERSION,
            )
        };
        if ret >= 0 {
            return u32::try_from(ret).map_err(|_| JailError::Syscall {
                call: "landlock_create_ruleset",
                errno: 0,
            });
        }
        match errno() {
            libc::ENOSYS | libc::EOPNOTSUPP => Ok(0),
            errno => Err(JailError::Syscall {
                call: "landlock_create_ruleset",
                errno,
            }),
        }
    }

    /// Outcome of enforcing a plan.
    pub struct Enforced {
        /// Paths skipped in best-effort mode.
        pub skipped: Vec<String>,
    }

    /// Create the ruleset, add every rule and restrict the calling thread.
    /// `PR_SET_NO_NEW_PRIVS` must already be set.
    pub fn enforce(plan: &LandlockPlan, strict: bool) -> Result<Enforced, JailError> {
        let attr = RulesetAttr {
            handled_access_fs: plan.handled_fs,
            handled_access_net: plan.handled_net,
            scoped: plan.scoped,
        };
        // Pass only the fields this ABI knows; older kernels reject unknown
        // non-zero trailing fields.
        let size = match plan.abi {
            0..=3 => 8usize,
            4 | 5 => 16,
            _ => 24,
        };
        // SAFETY: `attr` is a live, properly aligned struct of at least `size`
        // bytes; the kernel copies it and keeps no pointer.
        let fd = unsafe { libc::syscall(SYS_LANDLOCK_CREATE_RULESET, &attr as *const RulesetAttr, size, 0u32) };
        if fd < 0 {
            return Err(JailError::Syscall {
                call: "landlock_create_ruleset",
                errno: errno(),
            });
        }
        let fd = i32::try_from(fd).map_err(|_| JailError::Syscall {
            call: "landlock_create_ruleset",
            errno: 0,
        })?;
        // SAFETY: the kernel returned a new descriptor that we now own.
        let ruleset = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut skipped = Vec::new();
        for rule in &plan.paths {
            let c_path = CString::new(rule.path.as_os_str().as_bytes())
                .map_err(|_| JailError::InvalidPolicy("path contains a NUL byte".into()))?;
            // SAFETY: `c_path` is a valid NUL-terminated string; O_PATH opens
            // no file content and the descriptor is owned below.
            let raw = unsafe { libc::open(c_path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
            if raw < 0 {
                let errno = errno();
                if strict {
                    return Err(JailError::PathUnavailable {
                        path: rule.path.clone(),
                        errno,
                    });
                }
                skipped.push(format!("{} (errno {errno})", rule.path.display()));
                continue;
            }
            // SAFETY: `open` returned a new descriptor that we now own.
            let parent = unsafe { OwnedFd::from_raw_fd(raw) };
            let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            // SAFETY: `parent` is open and `stat` points to writable storage.
            if unsafe { libc::fstat(parent.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
                return Err(JailError::Syscall {
                    call: "fstat",
                    errno: errno(),
                });
            }
            // SAFETY: fstat returned 0, so the struct is initialized.
            let is_dir = unsafe { stat.assume_init() }.st_mode & libc::S_IFMT == libc::S_IFDIR;
            let access = if is_dir {
                rule.access
            } else {
                rule.access & fs::FILE_ONLY
            };
            if access == 0 {
                continue;
            }
            let attr = PathBeneathAttr {
                allowed_access: access,
                parent_fd: parent.as_raw_fd(),
            };
            // SAFETY: `attr` is a live packed struct matching the kernel ABI.
            let ret = unsafe {
                libc::syscall(
                    SYS_LANDLOCK_ADD_RULE,
                    ruleset.as_raw_fd(),
                    LANDLOCK_RULE_PATH_BENEATH,
                    &attr as *const PathBeneathAttr,
                    0u32,
                )
            };
            if ret != 0 {
                return Err(JailError::Syscall {
                    call: "landlock_add_rule",
                    errno: errno(),
                });
            }
        }
        for (port, access) in &plan.ports {
            let attr = NetPortAttr {
                allowed_access: *access,
                port: u64::from(*port),
            };
            // SAFETY: `attr` is a live packed struct matching the kernel ABI.
            let ret = unsafe {
                libc::syscall(
                    SYS_LANDLOCK_ADD_RULE,
                    ruleset.as_raw_fd(),
                    LANDLOCK_RULE_NET_PORT,
                    &attr as *const NetPortAttr,
                    0u32,
                )
            };
            if ret != 0 {
                return Err(JailError::Syscall {
                    call: "landlock_add_rule",
                    errno: errno(),
                });
            }
        }
        // SAFETY: valid ruleset descriptor and zero flags.
        let ret = unsafe { libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset.as_raw_fd(), 0u32) };
        if ret != 0 {
            return Err(JailError::Syscall {
                call: "landlock_restrict_self",
                errno: errno(),
            });
        }
        Ok(Enforced { skipped })
    }
}
