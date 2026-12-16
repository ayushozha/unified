use wlk_abi::{FcntlCmd, Fd, FdPair, OpenFlags, Ulong};
use wlk_kernel::Kernel;
use wlk_syscalls::{Control, Syscall, TaskId};

use crate::{BridgeMemory, platform::Request};

pub(super) enum Translation {
    Call(Syscall),
    Return(i64),
}

pub(super) fn translate(
    request: Request,
    memory: &mut BridgeMemory,
    kernel: &Kernel,
    task: TaskId,
) -> Option<Translation> {
    let fd = Fd(request.args[0] as i32);
    match request.nr {
        libc::SYS_dup => Some(Translation::Call(Syscall::Dup { fildes: fd })),
        libc::SYS_dup2 => {
            let newfd = Fd(request.args[1] as i32);
            if fd == newfd {
                return Some(Translation::Return(match fd_error(kernel, task, fd) {
                    Some(error) => error,
                    None => i64::from(fd.0),
                }));
            }
            Some(Translation::Call(Syscall::Dup3 {
                oldfd: fd,
                newfd,
                flags: OpenFlags::empty(),
            }))
        }
        libc::SYS_dup3 => Some(Translation::Call(Syscall::Dup3 {
            oldfd: fd,
            newfd: Fd(request.args[1] as i32),
            flags: OpenFlags(request.args[2] as u32),
        })),
        libc::SYS_fcntl => Some(translate_fcntl(request, memory, kernel, task, fd)),
        libc::SYS_pipe | libc::SYS_pipe2 => {
            let guest_fds = match memory.map(request.args[0], 2 * size_of::<i32>(), false, true) {
                Ok(addr) => addr,
                Err(_) => return Some(Translation::Return(-(libc::EFAULT as i64))),
            };
            let flags = if request.nr == libc::SYS_pipe {
                OpenFlags::empty()
            } else {
                OpenFlags(request.args[1] as u32)
            };
            Some(Translation::Call(Syscall::Pipe2 {
                fildes: FdPair::new(guest_fds),
                flags,
            }))
        }
        _ => None,
    }
}

/// x86_64's `struct flock`, whose 64-bit offsets give it WLK's `struct flock64` layout.
const NATIVE_FLOCK_BYTES: usize = 32;

fn translate_fcntl(
    request: Request,
    memory: &mut BridgeMemory,
    kernel: &Kernel,
    task: TaskId,
    fd: Fd,
) -> Translation {
    // Record locks: the native structure maps in place under the `*64` commands, which are
    // what take `struct flock64` in WLK; the open file description locks take it as well.
    let lock = match request.args[1] as i32 {
        libc::F_GETLK => Some((FcntlCmd::F_GETLK64, true)),
        libc::F_SETLK => Some((FcntlCmd::F_SETLK64, false)),
        libc::F_SETLKW => Some((FcntlCmd::F_SETLKW64, false)),
        libc::F_OFD_GETLK => Some((FcntlCmd::F_OFD_GETLK, true)),
        libc::F_OFD_SETLK => Some((FcntlCmd::F_OFD_SETLK, false)),
        libc::F_OFD_SETLKW => Some((FcntlCmd::F_OFD_SETLKW, false)),
        _ => None,
    };
    if let Some((cmd, writes)) = lock {
        return match memory.map(request.args[2], NATIVE_FLOCK_BYTES, true, writes) {
            Ok(lock) => Translation::Call(Syscall::Fcntl64 {
                fd,
                cmd,
                arg: lock as Ulong,
            }),
            Err(_) => Translation::Return(-(libc::EFAULT as i64)),
        };
    }
    let cmd = match request.args[1] as i32 {
        libc::F_DUPFD => FcntlCmd::F_DUPFD,
        libc::F_DUPFD_CLOEXEC => FcntlCmd::F_DUPFD_CLOEXEC,
        libc::F_GETFD => FcntlCmd::F_GETFD,
        libc::F_SETFD => FcntlCmd::F_SETFD,
        libc::F_GETFL => FcntlCmd::F_GETFL,
        libc::F_SETFL => FcntlCmd::F_SETFL,
        _ => {
            // TODO(native): convert the remaining pointerful fcntl commands (F_GETOWN_EX).
            return Translation::Return(
                fd_error(kernel, task, fd).unwrap_or(-(libc::ENOSYS as i64)),
            );
        }
    };
    Translation::Call(Syscall::Fcntl64 {
        fd,
        cmd,
        arg: request.args[2] as Ulong,
    })
}

fn fd_error(kernel: &Kernel, task: TaskId, fd: Fd) -> Option<i64> {
    match kernel.snapshot_descriptors(task, &[fd]) {
        Ok(set) if set.get(fd).is_some_and(|descriptor| descriptor.present) => None,
        Ok(_) => Some(-(libc::EBADF as i64)),
        Err(error) => Some(-(error.0 as i64)),
    }
}
