//! The Linux enforcement sequence.

use crate::landlock;
use crate::policy::{Enforcement, OuterJailPolicy};
use crate::seccomp::{self, Arch};
use crate::{JailError, JailReport};
use std::time::Instant;

const SECCOMP_SET_MODE_FILTER: libc::c_ulong = 1;
const SECCOMP_FILTER_FLAG_TSYNC: libc::c_ulong = 1;

#[repr(C)]
struct SockFprog {
    len: libc::c_ushort,
    filter: *const seccomp::SockFilter,
}

fn errno() -> i32 {
    std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
}

fn thread_count() -> Result<usize, JailError> {
    let dir = std::fs::read_dir("/proc/self/task")
        .map_err(|e| JailError::ThreadCountUnknown(e.raw_os_error().unwrap_or(0)))?;
    let mut count = 0usize;
    for entry in dir {
        entry.map_err(|e| JailError::ThreadCountUnknown(e.raw_os_error().unwrap_or(0)))?;
        count += 1;
    }
    Ok(count)
}

fn install_seccomp(program: &[seccomp::SockFilter]) -> Result<(), JailError> {
    let len = libc::c_ushort::try_from(program.len()).map_err(|_| JailError::ProgramTooLarge(program.len()))?;
    let prog = SockFprog {
        len,
        filter: program.as_ptr(),
    };
    // SAFETY: `prog` points to `len` valid instructions that outlive the call;
    // the kernel copies the program. TSYNC applies it to every thread or fails.
    let ret = unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            SECCOMP_SET_MODE_FILTER,
            SECCOMP_FILTER_FLAG_TSYNC,
            &prog as *const SockFprog,
        )
    };
    match ret {
        0 => Ok(()),
        // With TSYNC a positive value is the ID of a thread that could not sync.
        tid if tid > 0 => Err(JailError::Syscall {
            call: "seccomp(TSYNC)",
            errno: libc::ESRCH,
        }),
        _ => Err(JailError::Syscall {
            call: "seccomp",
            errno: errno(),
        }),
    }
}

pub(crate) fn apply(policy: &OuterJailPolicy) -> Result<JailReport, JailError> {
    let started = Instant::now();
    policy.validate()?;
    let strict = policy.enforcement == Enforcement::Strict;
    let arch = Arch::current().ok_or_else(|| JailError::Unsupported {
        target: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
    })?;
    let mut report = JailReport::default();

    if policy.require_single_thread {
        match thread_count() {
            Ok(1) => {}
            Ok(n) => return Err(JailError::MultipleThreads(n)),
            Err(error) if strict => return Err(error),
            Err(error) => report.warnings.push(format!("{error}; continuing")),
        }
    }

    // Build the filter before changing anything, so a policy error leaves the
    // process untouched.
    let program = seccomp::build_program(policy, arch, std::process::id())?;

    // SAFETY: plain prctl with integer arguments.
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err(JailError::Syscall {
            call: "prctl(PR_SET_NO_NEW_PRIVS)",
            errno: errno(),
        });
    }
    report.no_new_privs = true;

    let abi = landlock::sys::abi()?;
    report.landlock_abi = abi;
    let plan = landlock::plan(policy, abi)?;
    report.warnings.extend(plan.warnings.iter().cloned());
    if abi > 0 {
        let enforced = landlock::sys::enforce(&plan, strict)?;
        for path in enforced.skipped {
            report.warnings.push(format!("skipped missing path {path}"));
        }
        report.landlock_enforced = true;
    }

    match install_seccomp(&program) {
        Ok(()) => {
            report.seccomp_installed = true;
            report.seccomp_instructions = program.len();
        }
        Err(JailError::Syscall { errno, .. }) if !strict && (errno == libc::ENOSYS || errno == libc::EINVAL) => {
            report.warnings.push(format!(
                "seccomp is unavailable (errno {errno}); system calls are not filtered"
            ));
        }
        Err(error) => return Err(error),
    }
    report.setup_ns = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    Ok(report)
}
