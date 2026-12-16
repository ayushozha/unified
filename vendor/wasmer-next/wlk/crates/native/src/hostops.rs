//! Calls the adapter serves on host objects ([`crate::hostfd`]) rather than in WLK.
//!
//! `memfd_create` makes a host memfd, so its pages can be shared natively with other processes
//! and, through `SCM_RIGHTS`, with host programs. Seals, `fallocate` and shared mappings of a
//! host object act on its host descriptor; WLK keeps its descriptor number and position.

use std::{
    ffi::CString,
    os::fd::{FromRawFd, OwnedFd, RawFd},
    sync::{Arc, Mutex},
};

use wlk_abi::{Fd, OpenFlags};
use wlk_kernel::Kernel;
use wlk_syscalls::TaskId;

use crate::{
    AliasRegistry, BridgeMemory,
    hostfd::{self, HostObject, Kind},
    hostsock,
    injection::{self, Injection},
    platform::Request,
};

/// Linux's `MFD_NAME_MAX`.
const MFD_NAME_MAX: usize = 249;
const MEMFD_FLAGS: u32 = libc::MFD_CLOEXEC
    | libc::MFD_ALLOW_SEALING
    | libc::MFD_HUGETLB
    | libc::MFD_NOEXEC_SEAL
    | libc::MFD_EXEC;

/// Calls whose first argument may be a host socket the adapter serves.
const SOCKET_CALLS: [i64; 27] = [
    libc::SYS_statx,
    libc::SYS_lseek,
    libc::SYS_pread64,
    libc::SYS_pwrite64,
    libc::SYS_preadv,
    libc::SYS_pwritev,
    libc::SYS_preadv2,
    libc::SYS_pwritev2,
    libc::SYS_sendmsg,
    libc::SYS_recvmsg,
    libc::SYS_sendmmsg,
    libc::SYS_recvmmsg,
    libc::SYS_read,
    libc::SYS_write,
    libc::SYS_readv,
    libc::SYS_writev,
    libc::SYS_recvfrom,
    libc::SYS_sendto,
    libc::SYS_shutdown,
    libc::SYS_getsockname,
    libc::SYS_getpeername,
    libc::SYS_getsockopt,
    libc::SYS_setsockopt,
    libc::SYS_ioctl,
    libc::SYS_fstat,
    libc::SYS_newfstatat,
    libc::SYS_connect,
];

/// Descriptor operations handled before typed WLK dispatch. Keep the raw
/// syscall number and result, and name the same operation as the translator.
/// Legacy pipe is pipe2 with empty flags (see newfd::translate).
pub(crate) fn trace_suffix(nr: i64) -> &'static str {
    match nr {
        libc::SYS_pipe | libc::SYS_pipe2 => " (Pipe2)",
        libc::SYS_memfd_create => " (MemfdCreate)",
        libc::SYS_fcntl => " (Fcntl64)",
        libc::SYS_fallocate => " (Fallocate)",
        _ => "",
    }
}

/// Serve `request` on host objects; `None` leaves it to WLK.
pub(crate) async fn handle(
    request: Request,
    kernel: &Kernel,
    task: TaskId,
    mm_id: u64,
    aliases: Arc<Mutex<AliasRegistry>>,
) -> Option<i64> {
    let mut memory = BridgeMemory::new(request.pid, mm_id, aliases);
    let a = request.args;
    if SOCKET_CALLS.contains(&request.nr)
        && let Some(object) = hostfd::identify(kernel, task, &memory, Fd(a[0] as i32)).await
    {
        // A host file's status is the host's, so twins of one file have its identity.
        let raw = if object.kind == Kind::File {
            hostsock::stat(request, object.raw())
        } else {
            hostsock::serve(kernel, task, &mut memory, request, &object).await
        };
        if raw.is_some() {
            return raw;
        }
    }
    if request.nr == libc::SYS_connect {
        return hostsock::connect(kernel, task, &mut memory, request).await;
    }
    match request.nr {
        libc::SYS_memfd_create => Some(memfd_create(kernel, task, &memory, a).await),
        libc::SYS_pipe | libc::SYS_pipe2 => {
            let flags = if request.nr == libc::SYS_pipe {
                0
            } else {
                a[1] as i32
            };
            Some(pipe(kernel, task, &memory, a[0], flags).await)
        }
        libc::SYS_fcntl if matches!(a[1] as i32, libc::F_GETPIPE_SZ | libc::F_SETPIPE_SZ) => {
            // A host pipe's size is the host's; WLK's own pipes keep theirs.
            let object = hostfd::identify(kernel, task, &memory, Fd(a[0] as i32)).await?;
            Some(if object.kind == Kind::Stream {
                // SAFETY: a scalar fcntl on a live host descriptor.
                host_result(unsafe {
                    libc::fcntl(object.raw(), a[1] as i32, a[2] as libc::c_int) as isize
                })
            } else {
                -(libc::EBADF as i64)
            })
        }
        libc::SYS_fcntl if matches!(a[1] as i32, libc::F_ADD_SEALS | libc::F_GET_SEALS) => {
            let object = hostfd::identify(kernel, task, &memory, Fd(a[0] as i32)).await;
            Some(match object {
                // SAFETY: a scalar fcntl on a live host descriptor.
                Some(object) => host_result(unsafe {
                    libc::fcntl(object.raw(), a[1] as i32, a[2] as libc::c_int) as isize
                }),
                // TODO(native): WLK's own memfds keep seals in WLK; translate them there.
                None => -(libc::EINVAL as i64),
            })
        }
        libc::SYS_fallocate => {
            let object = hostfd::identify(kernel, task, &memory, Fd(a[0] as i32)).await?;
            // SAFETY: fallocate on a live host descriptor.
            Some(host_result(unsafe {
                libc::fallocate(
                    object.raw(),
                    a[1] as i32,
                    a[2] as libc::off_t,
                    a[3] as libc::off_t,
                ) as isize
            }))
        }
        _ => None,
    }
}

fn host_result(result: isize) -> i64 {
    if result >= 0 {
        result as i64
    } else {
        -(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO) as i64)
    }
}

async fn memfd_create(kernel: &Kernel, task: TaskId, memory: &BridgeMemory, a: [u64; 6]) -> i64 {
    let flags = a[1] as u32;
    if flags & !MEMFD_FLAGS != 0 {
        return -(libc::EINVAL as i64);
    }
    let Some(name) = read_name(memory.pid(), a[0]) else {
        return -(libc::EFAULT as i64);
    };
    let Ok(name) = CString::new(name) else {
        return -(libc::EINVAL as i64);
    };
    // The supervisor's copy never reaches an exec; the guest's CLOEXEC is WLK's.
    let host_flags = flags | libc::MFD_CLOEXEC;
    // SAFETY: a NUL-terminated name and valid flags.
    let fd = unsafe { libc::memfd_create(name.as_ptr(), host_flags) };
    if fd < 0 {
        return host_result(-1);
    }
    // SAFETY: memfd_create returned a new descriptor that only this supervisor owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    let mut open = OpenFlags::empty();
    if flags & libc::MFD_CLOEXEC != 0 {
        open |= OpenFlags::O_CLOEXEC;
    }
    hostfd::materialize(kernel, task, memory, fd, Kind::File, None, open).await
}

/// `pipe2` as a host pipe, so either end can go to a host program over `SCM_RIGHTS` (the
/// Wayland clipboard sends one to the compositor). Each end is a host object.
async fn pipe(kernel: &Kernel, task: TaskId, memory: &BridgeMemory, out: u64, flags: i32) -> i64 {
    if flags & !(libc::O_CLOEXEC | libc::O_NONBLOCK | libc::O_DIRECT) != 0 {
        return -(libc::EINVAL as i64);
    }
    let mut fds = [0; 2];
    // The supervisor's ends never reach an exec, and block only for host programs: the
    // adapter serves the guest's blocking calls itself.
    // SAFETY: pipe2 writes two descriptors into the array.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | (flags & libc::O_DIRECT)) } != 0 {
        return host_result(-1);
    }
    // SAFETY: pipe2 returned two new descriptors only this supervisor owns.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    let open = OpenFlags((flags & (libc::O_CLOEXEC | libc::O_NONBLOCK)) as u32);
    let first = hostfd::materialize(kernel, task, memory, read, Kind::Stream, None, open).await;
    if first < 0 {
        return first;
    }
    let second = hostfd::materialize(kernel, task, memory, write, Kind::Stream, None, open).await;
    if second < 0 {
        close(kernel, task, memory, Fd(first as i32)).await;
        return second;
    }
    let wlk = [first as i32, second as i32];
    let bytes: Vec<u8> = wlk.iter().flat_map(|fd| fd.to_le_bytes()).collect();
    if !crate::write_remote(memory.pid(), out, &bytes) {
        for fd in wlk {
            close(kernel, task, memory, Fd(fd)).await;
        }
        return -(libc::EFAULT as i64);
    }
    0
}

async fn close(kernel: &Kernel, task: TaskId, memory: &BridgeMemory, fd: Fd) {
    use wlk_kernel::{Dispatch, SyscallEntry};
    use wlk_syscalls::{Caller, Layer, Syscall};
    let caller = Caller::new(task, memory).with_process_fork_allowed(false);
    let _ = SyscallEntry(Dispatch)
        .call(&caller, Syscall::Close { fd }, kernel)
        .await;
}

/// A memfd name, which Linux limits to [`MFD_NAME_MAX`] bytes before its NUL.
fn read_name(pid: libc::pid_t, address: u64) -> Option<Vec<u8>> {
    let mut bytes = vec![0u8; MFD_NAME_MAX + 1];
    let mut len = bytes.len();
    while len > 0 && !crate::read_remote(pid, address, &mut bytes[..len]) {
        len /= 2;
    }
    let end = bytes[..len].iter().position(|byte| *byte == 0)?;
    bytes.truncate(end);
    Some(bytes)
}

/// Map host object `object` into the tracee: it opens the supervisor's descriptor through
/// `/proc`, maps it natively and closes it again, all in one injection session.
pub(crate) fn map(request: Request, object: &HostObject) -> std::io::Result<i64> {
    if object.kind != Kind::File {
        return Ok(-(libc::ENODEV as i64));
    }
    map_raw(request, object.raw(), object.access_mode())
}

/// Map the supervisor's host file `fd`, open with `access`, into the tracee as `request` asks.
pub(crate) fn map_raw(request: Request, fd: RawFd, access: i32) -> std::io::Result<i64> {
    let a = request.args;
    // The reopen through /proc takes the descriptor's own access mode, so it never widens a
    // read-only descriptor (a compositor's keymap) into a writable shared mapping.
    let shared_write = a[2] as i32 & libc::PROT_WRITE != 0 && a[3] as i32 & libc::MAP_SHARED != 0;
    if access == libc::O_WRONLY || (shared_write && access != libc::O_RDWR) {
        return Ok(-(libc::EACCES as i64));
    }
    // SAFETY: getpid has no preconditions.
    let supervisor = unsafe { libc::getpid() };
    let mut path = format!("/proc/{supervisor}/fd/{fd}").into_bytes();
    path.push(0);
    let mut injection = match Injection::begin(request.pid) {
        Ok(injection) => injection,
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {
            return Ok(-(libc::ENOSYS as i64));
        }
        Err(error) => return Err(error),
    };
    // Below the red zone of the stopped task's stack, which the injection's calls do not use.
    let scratch = (request.sp - 128 - path.len() as u64) & !15;
    let result = (|| {
        injection::write_remote(request.pid, scratch, &path)?;
        let fd = injection.call(
            libc::SYS_openat,
            [
                libc::AT_FDCWD as u64,
                scratch,
                (access | libc::O_CLOEXEC) as u64,
                0,
                0,
                0,
            ],
        )?;
        if fd < 0 {
            return Ok(fd);
        }
        let mapped = injection.call(libc::SYS_mmap, [a[0], a[1], a[2], a[3], fd as u64, a[5]])?;
        injection.call(libc::SYS_close, [fd as u64, 0, 0, 0, 0, 0])?;
        Ok(mapped)
    })();
    injection.finish()?;
    result
}

#[cfg(test)]
mod tests {
    use super::trace_suffix;

    #[test]
    fn descriptor_names_match_typed_dispatch_only_for_supported_calls() {
        for (nr, expected) in [
            (libc::SYS_pipe, " (Pipe2)"),
            (libc::SYS_pipe2, " (Pipe2)"),
            (libc::SYS_memfd_create, " (MemfdCreate)"),
            (libc::SYS_fcntl, " (Fcntl64)"),
            (libc::SYS_fallocate, " (Fallocate)"),
            (libc::SYS_read, ""),
            (-1, ""),
            (i64::MAX, ""),
        ] {
            assert_eq!(trace_suffix(nr), expected);
        }
    }
}
