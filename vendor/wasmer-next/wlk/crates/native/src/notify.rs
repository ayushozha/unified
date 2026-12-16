//! Copies of supervisor descriptors in a tracee's native descriptor table, through the seccomp
//! user-notification listener.
//!
//! A host object's `ioctl`s and mappings that must run natively (a DRM device, whose ioctls
//! carry pointers into the tracee) need the tracee itself to hold the same open file. The
//! tracee's seccomp filter is installed with a notification listener
//! (`SECCOMP_FILTER_FLAG_NEW_LISTENER`) that the supervisor takes over at the tracee's first
//! `execve`. The filter answers one marker call with `SECCOMP_RET_USER_NOTIF`: the supervisor
//! injects the marker, receives its notification and answers it with
//! `SECCOMP_IOCTL_NOTIF_ADDFD` (`SETFD | SEND`), which installs its descriptor in the caller at
//! the requested number and completes the call. The copy is the same open file, so GEM
//! handles, DRM events and dma-buf state are shared with the supervisor's descriptor.
//!
//! The marker's first argument is a random cookie built into the filter, so a guest cannot
//! raise notifications of its own. `SECCOMP_ADDFD_FLAG_SEND` needs Linux 5.14 (or a backport,
//! which the supervisor probes for); without it, host devices stay unavailable.

use std::{
    io,
    os::fd::{AsRawFd, OwnedFd, RawFd},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use crate::injection::Injection;

/// The marker call's number: none that Linux has.
pub(crate) const MARKER: u32 = 0x0fff;

pub(crate) const SECCOMP_FILTER_FLAG_NEW_LISTENER: libc::c_ulong = 1 << 3;
pub(crate) const SECCOMP_RET_USER_NOTIF: u32 = 0x7fc0_0000;

const SECCOMP_IOCTL_NOTIF_RECV: libc::c_ulong = 0xc050_2100;
const SECCOMP_IOCTL_NOTIF_SEND: libc::c_ulong = 0xc018_2101;
const SECCOMP_IOCTL_NOTIF_ADDFD: libc::c_ulong = 0x4018_2103;
const SECCOMP_ADDFD_FLAG_SETFD: u32 = 1;
const SECCOMP_ADDFD_FLAG_SEND: u32 = 2;
const WAIT_ALL: libc::c_int = 0x4000_0000; // __WALL

/// How long the supervisor waits for the injected marker's notification.
const NOTIFICATION_TIMEOUT_MS: libc::c_int = 5000;

/// `struct seccomp_notif`.
#[repr(C)]
#[derive(Default)]
struct Notification {
    id: u64,
    pid: u32,
    flags: u32,
    nr: i32,
    arch: u32,
    instruction_pointer: u64,
    args: [u64; 6],
}

/// `struct seccomp_notif_resp`.
#[repr(C)]
struct Response {
    id: u64,
    val: i64,
    error: i32,
    flags: u32,
}

/// `struct seccomp_notif_addfd`.
#[repr(C)]
struct AddFd {
    id: u64,
    flags: u32,
    srcfd: u32,
    newfd: u32,
    newfd_flags: u32,
}

/// Whether `listener` can install descriptors and answer in one step
/// (`SECCOMP_ADDFD_FLAG_SEND`, Linux 5.14, or a backport): an `ADDFD` for no notification
/// fails with `ENOENT` where it can, and with `EINVAL` where the flag or the call is unknown.
fn installs_and_answers(listener: &OwnedFd) -> bool {
    let add = AddFd {
        id: 0,
        flags: SECCOMP_ADDFD_FLAG_SEND,
        srcfd: listener.as_raw_fd() as u32,
        newfd: 0,
        newfd_flags: 0,
    };
    // SAFETY: ADDFD reads a struct seccomp_notif_addfd.
    let result = unsafe { libc::ioctl(listener.as_raw_fd(), SECCOMP_IOCTL_NOTIF_ADDFD, &add) };
    result < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT)
}

/// The marker's cookie, fixed for the supervisor's lifetime.
pub(crate) fn cookie() -> u64 {
    static COOKIE: OnceLock<u64> = OnceLock::new();
    *COOKIE.get_or_init(|| {
        let mut bytes = [0u8; 8];
        // SAFETY: getrandom fills the buffer it is given.
        while unsafe { libc::getrandom(bytes.as_mut_ptr().cast(), bytes.len(), 0) } != 8 {}
        u64::from_ne_bytes(bytes)
    })
}

static LISTENER: OnceLock<OwnedFd> = OnceLock::new();

/// Take over the listener the tracee `pid` holds before its first `execve`, which closes the
/// tracee's copy (the listener is close-on-exec).
pub(crate) fn adopt_listener(pid: libc::pid_t) {
    if LISTENER.get().is_some() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return;
    };
    for entry in entries.flatten() {
        let is_listener = std::fs::read_link(entry.path())
            .is_ok_and(|link| link.as_os_str() == "anon_inode:seccomp notify");
        let fd = entry.file_name().to_str().and_then(|fd| fd.parse().ok());
        if let (true, Some(fd)) = (is_listener, fd)
            && let Ok(listener) = crate::device::fds::take_copy(pid, fd)
        {
            if installs_and_answers(&listener) {
                let _ = LISTENER.set(listener);
            }
            return;
        }
    }
}

/// Whether host descriptors can be installed in tracees; says once why not when they cannot.
pub(crate) fn available() -> bool {
    if LISTENER.get().is_some() {
        return true;
    }
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.swap(true, Ordering::Relaxed) {
        eprintln!(
            "[wlk-native] host devices are unavailable: passing them to the guest needs \
             seccomp descriptor installation with SECCOMP_ADDFD_FLAG_SEND (Linux 5.14 or later)"
        );
    }
    false
}

/// How a plant ended other than with the descriptor in place.
pub(crate) enum NotInstalled {
    /// A signal came first: the task's own syscall runs again, after the signal if this
    /// carries one (to resume the task with), else when the caller restarts it.
    Interrupted(Option<i32>),
    Failed(io::Error),
}

/// Install a copy of supervisor descriptor `fd` in native task `tid`'s descriptor table at
/// number `at`, replacing whatever the tracee held there, with `FD_CLOEXEC` as `cloexec`. The
/// tracee must be stopped at a seccomp stop; its current syscall is consumed, so the caller
/// restarts or answers it (with `Interrupted(Some(signal))`, resumes it with the signal).
pub(crate) fn install(
    tid: libc::pid_t,
    fd: RawFd,
    at: i32,
    cloexec: bool,
) -> Result<(), NotInstalled> {
    let listener = LISTENER
        .get()
        .ok_or_else(|| NotInstalled::Failed(io::Error::from_raw_os_error(libc::ENOTSUP)))?;
    let mut injection = Injection::begin(tid).map_err(NotInstalled::Failed)?;
    let installed = injection.call_notified(MARKER as i64, [cookie(), 0, 0, 0, 0, 0], || {
        answer(listener, tid, fd, at, cloexec)
    });
    injection.finish().map_err(NotInstalled::Failed)?;
    let raw = installed.map_err(|error| {
        match error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<crate::injection::SignalStop>())
        {
            Some(stop) => NotInstalled::Interrupted(Some(stop.0)),
            None => NotInstalled::Failed(error),
        }
    })?;
    match raw {
        raw if raw == i64::from(at) => Ok(()),
        // ERESTARTSYS and its kin: a signal interrupted the marker, and is still pending.
        -516..=-512 => Err(NotInstalled::Interrupted(None)),
        raw if (-4095..0).contains(&raw) => Err(NotInstalled::Failed(
            io::Error::from_raw_os_error(-raw as i32),
        )),
        _ => Err(NotInstalled::Failed(io::Error::other(
            "the descriptor landed elsewhere",
        ))),
    }
}

/// How long [`answer`] waits for the notification between looks at the tracee.
const SLICE_MS: libc::c_int = 20;

/// Answer the marker task `tid` raised by installing `fd` at `at` in it. A signal makes the
/// kernel withdraw a notification not yet received, and the task stops at the marker's exit
/// with the call interrupted: that stop's status, which this consumed, is returned instead.
fn answer(
    listener: &OwnedFd,
    tid: libc::pid_t,
    fd: RawFd,
    at: i32,
    cloexec: bool,
) -> io::Result<Option<libc::c_int>> {
    let mut waited = 0;
    loop {
        let mut poll = libc::pollfd {
            fd: listener.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one live pollfd.
        match unsafe { libc::poll(&mut poll, 1, SLICE_MS) } {
            1 => {}
            0 => {
                let mut status = 0;
                // SAFETY: waitpid writes the status of the given tracee to a live pointer.
                if unsafe { libc::waitpid(tid, &mut status, WAIT_ALL | libc::WNOHANG) } == tid {
                    if !libc::WIFSTOPPED(status) {
                        return Err(io::Error::other("the tracee went away"));
                    }
                    return Ok(Some(status));
                }
                waited += SLICE_MS;
                if waited >= NOTIFICATION_TIMEOUT_MS {
                    return Err(io::Error::from_raw_os_error(libc::ETIMEDOUT));
                }
                continue;
            }
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(error);
            }
        }
        let mut notification = Notification::default();
        // SAFETY: RECV fills a struct seccomp_notif.
        if unsafe {
            libc::ioctl(
                listener.as_raw_fd(),
                SECCOMP_IOCTL_NOTIF_RECV,
                &mut notification,
            )
        } != 0
        {
            let error = io::Error::last_os_error();
            // ENOENT: the caller went away (a signal) before it was received.
            if matches!(error.raw_os_error(), Some(libc::EINTR | libc::ENOENT)) {
                continue;
            }
            return Err(error);
        }
        let ours = notification.pid == tid as u32
            && notification.nr == MARKER as i32
            && notification.args[0] == cookie();
        if !ours {
            // Not possible without the cookie; fail whatever it is.
            let response = Response {
                id: notification.id,
                val: 0,
                error: -libc::ENOSYS,
                flags: 0,
            };
            // SAFETY: SEND reads a struct seccomp_notif_resp.
            unsafe { libc::ioctl(listener.as_raw_fd(), SECCOMP_IOCTL_NOTIF_SEND, &response) };
            continue;
        }
        let add = AddFd {
            id: notification.id,
            flags: SECCOMP_ADDFD_FLAG_SETFD | SECCOMP_ADDFD_FLAG_SEND,
            srcfd: fd as u32,
            newfd: at as u32,
            newfd_flags: if cloexec { libc::O_CLOEXEC as u32 } else { 0 },
        };
        // SAFETY: ADDFD reads a struct seccomp_notif_addfd.
        if unsafe { libc::ioctl(listener.as_raw_fd(), SECCOMP_IOCTL_NOTIF_ADDFD, &add) } < 0 {
            let error = io::Error::last_os_error();
            let response = Response {
                id: notification.id,
                val: 0,
                error: -error.raw_os_error().unwrap_or(libc::EIO),
                flags: 0,
            };
            // SAFETY: SEND reads a struct seccomp_notif_resp.
            unsafe { libc::ioctl(listener.as_raw_fd(), SECCOMP_IOCTL_NOTIF_SEND, &response) };
        }
        return Ok(None);
    }
}

/// The filter rule that raises a notification for the marker with the cookie, to put before
/// the filter's other rules (the accumulator holds the syscall number).
pub(crate) fn marker_rule(cookie: u64) -> Vec<libc::sock_filter> {
    const LD_ABS: u16 = 0x20;
    const JEQ: u16 = 0x15;
    const RET: u16 = 0x06;
    let rule = |code, jt, jf, k| libc::sock_filter { code, jt, jf, k };
    vec![
        rule(JEQ, 0, 6, MARKER),
        rule(LD_ABS, 0, 0, 16),
        rule(JEQ, 0, 3, cookie as u32),
        rule(LD_ABS, 0, 0, 20),
        rule(JEQ, 0, 1, (cookie >> 32) as u32),
        rule(RET, 0, 0, SECCOMP_RET_USER_NOTIF),
        rule(
            RET,
            0,
            0,
            crate::platform::SECCOMP_RET_ERRNO | libc::ENOSYS as u32,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notification_structs_match_the_kernel() {
        assert_eq!(std::mem::size_of::<Notification>(), 80);
        assert_eq!(std::mem::size_of::<Response>(), 24);
        assert_eq!(std::mem::size_of::<AddFd>(), 24);
    }
}
