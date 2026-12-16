//! Linux x86_64 filesystem syscall translation for the native tracee.

use std::{cell::RefCell, io};
use wlk_abi::{
    AccessMode, AtFlags, Buf, ConstKernelTimespecArray, Cstr, FadviseAdvice, Fd, FlockOp,
    GuestLayout, InotifyInitFlags, InotifyMask, LinuxDirent64Ptr, OpenFlags, RenameFlags, Statfs64,
    Statfs64Ptr, Statx, StatxMask, StatxPtr,
};
use wlk_kernel::{Dispatch, Kernel, SyscallEntry};
use wlk_syscalls::{Caller, Control, Fault, Layer, LocalFuture, Syscall, TaskId, UserMemory};

use crate::{BridgeMemory, platform::Request};

const PATH_BYTES: usize = 4096;

/// Translate filesystem syscalls whose Linux and WLK result layouts are compatible.
///
/// Stat-family calls need a statx-to-`struct stat` output conversion and are handled by the
/// caller's separate post-dispatch path.
pub fn translate(request: Request, memory: &mut BridgeMemory) -> io::Result<Option<Syscall>> {
    let a = request.args;
    let at_fdcwd = Fd(libc::AT_FDCWD);
    let call = match request.nr {
        libc::SYS_creat => Some(Syscall::Openat {
            dfd: at_fdcwd,
            filename: cstr(memory, a[0])?,
            flags: OpenFlags::O_CREAT | OpenFlags::O_WRONLY | OpenFlags::O_TRUNC,
            mode: a[1] as u32,
        }),
        libc::SYS_statfs | libc::SYS_fstatfs => {
            let buf = statfs_out(memory, a[1])?;
            Some(if request.nr == libc::SYS_statfs {
                Syscall::Statfs64 {
                    pathname: cstr(memory, a[0])?,
                    sz: Statfs64::SIZE as u32,
                    buf,
                }
            } else {
                Syscall::Fstatfs64 {
                    fd: Fd(a[0] as i32),
                    sz: Statfs64::SIZE as u32,
                    buf,
                }
            })
        }
        libc::SYS_fsync => Some(Syscall::Fsync {
            fd: Fd(a[0] as i32),
        }),
        libc::SYS_fdatasync => Some(Syscall::Fdatasync {
            fd: Fd(a[0] as i32),
        }),
        libc::SYS_flock => Some(Syscall::Flock {
            fd: Fd(a[0] as i32),
            cmd: FlockOp(a[1] as u32),
        }),
        // inotify events share their layout with Linux, so reads need no conversion.
        libc::SYS_inotify_init | libc::SYS_inotify_init1 => Some(Syscall::InotifyInit1 {
            flags: InotifyInitFlags(if request.nr == libc::SYS_inotify_init {
                0
            } else {
                a[0] as u32
            }),
        }),
        libc::SYS_inotify_add_watch => Some(Syscall::InotifyAddWatch {
            fd: Fd(a[0] as i32),
            pathname: cstr(memory, a[1])?,
            mask: InotifyMask(a[2] as u32),
        }),
        libc::SYS_inotify_rm_watch => Some(Syscall::InotifyRmWatch {
            fd: Fd(a[0] as i32),
            wd: a[1] as i32,
        }),
        // Mounts are WLK's (bind mounts and remounts within the guest's tree).
        libc::SYS_mount => Some(Syscall::Mount {
            dev_name: optional_cstr(memory, a[0])?,
            dir_name: cstr(memory, a[1])?,
            r#type: optional_cstr(memory, a[2])?,
            flags: wlk_abi::MountFlags(a[3] as u32),
            data: wlk_abi::ConstVoidPtr::new(if a[4] == 0 {
                0
            } else {
                memory.map(a[4], PATH_BYTES, true, false)?
            }),
        }),
        libc::SYS_umount2 => Some(Syscall::Umount2 {
            name: cstr(memory, a[0])?,
            flags: wlk_abi::UmountFlags(a[1] as u32),
        }),
        libc::SYS_chroot => Some(Syscall::Chroot {
            filename: cstr(memory, a[0])?,
        }),
        libc::SYS_pivot_root => Some(Syscall::PivotRoot {
            new_root: cstr(memory, a[0])?,
            put_old: cstr(memory, a[1])?,
        }),
        libc::SYS_unshare if a[0] <= u64::from(u32::MAX) => Some(Syscall::Unshare {
            unshare_flags: a[0] as u32,
        }),
        libc::SYS_setns => Some(Syscall::Setns {
            fd: Fd(a[0] as i32),
            flags: a[1] as i32,
        }),
        libc::SYS_ftruncate => Some(Syscall::Ftruncate64 {
            fd: Fd(a[0] as i32),
            length: a[1] as i64,
        }),
        libc::SYS_truncate => Some(Syscall::Truncate64 {
            path: cstr(memory, a[0])?,
            length: a[1] as i64,
        }),
        libc::SYS_fadvise64 => Some(Syscall::Fadvise6464 {
            fd: Fd(a[0] as i32),
            offset: a[1] as i64,
            len: a[2] as i64,
            advice: FadviseAdvice(a[3] as i32),
        }),
        21 => Some(Syscall::Faccessat {
            dfd: at_fdcwd,
            filename: cstr(memory, a[0])?,
            mode: AccessMode(a[1] as u32),
        }),
        80 => Some(Syscall::Chdir {
            filename: cstr(memory, a[0])?,
        }),
        81 => Some(Syscall::Fchdir {
            fd: Fd(a[0] as i32),
        }),
        82 => Some(Syscall::Renameat2 {
            olddfd: at_fdcwd,
            oldname: cstr(memory, a[0])?,
            newdfd: at_fdcwd,
            newname: cstr(memory, a[1])?,
            flags: RenameFlags(0),
        }),
        83 | 258 => Some(Syscall::Mkdirat {
            dfd: if request.nr == 83 {
                at_fdcwd
            } else {
                Fd(a[0] as i32)
            },
            pathname: cstr(memory, a[if request.nr == 83 { 0 } else { 1 }])?,
            mode: a[if request.nr == 83 { 1 } else { 2 }] as u32,
        }),
        84 => Some(Syscall::Unlinkat {
            dfd: at_fdcwd,
            pathname: cstr(memory, a[0])?,
            flag: AtFlags(libc::AT_REMOVEDIR as u32),
        }),
        87 => Some(Syscall::Unlinkat {
            dfd: at_fdcwd,
            pathname: cstr(memory, a[0])?,
            flag: AtFlags(0),
        }),
        88 => Some(Syscall::Symlinkat {
            oldname: cstr(memory, a[0])?,
            newdfd: at_fdcwd,
            newname: cstr(memory, a[1])?,
        }),
        89 => Some(readlinkat(memory, at_fdcwd, a[0], a[1], a[2])?),
        90 => Some(Syscall::Fchmodat {
            dfd: at_fdcwd,
            filename: cstr(memory, a[0])?,
            mode: a[1] as u32,
        }),
        91 => Some(Syscall::Fchmod {
            fd: Fd(a[0] as i32),
            mode: a[1] as u32,
        }),
        217 => {
            let count = crate::bounded_len(a[2]);
            let addr = memory.map(a[1], count, false, true)?;
            Some(Syscall::Getdents64 {
                fd: Fd(a[0] as i32),
                dirent: LinuxDirent64Ptr::new(addr),
                count: count as u32,
            })
        }
        263 => Some(Syscall::Unlinkat {
            dfd: Fd(a[0] as i32),
            pathname: cstr(memory, a[1])?,
            flag: AtFlags(a[2] as u32),
        }),
        264 => Some(Syscall::Renameat2 {
            olddfd: Fd(a[0] as i32),
            oldname: cstr(memory, a[1])?,
            newdfd: Fd(a[2] as i32),
            newname: cstr(memory, a[3])?,
            flags: RenameFlags(0),
        }),
        266 => Some(Syscall::Symlinkat {
            oldname: cstr(memory, a[0])?,
            newdfd: Fd(a[1] as i32),
            newname: cstr(memory, a[2])?,
        }),
        267 => Some(readlinkat(memory, Fd(a[0] as i32), a[1], a[2], a[3])?),
        268 => Some(Syscall::Fchmodat {
            dfd: Fd(a[0] as i32),
            filename: cstr(memory, a[1])?,
            mode: a[2] as u32,
        }),
        269 => Some(Syscall::Faccessat {
            dfd: Fd(a[0] as i32),
            filename: cstr(memory, a[1])?,
            mode: AccessMode(a[2] as u32),
        }),
        280 => {
            let times = if a[2] == 0 {
                ConstKernelTimespecArray::new(0)
            } else {
                ConstKernelTimespecArray::new(memory.map(a[2], 32, true, false)?)
            };
            Some(Syscall::UtimensatTime64 {
                dfd: Fd(a[0] as i32),
                filename: cstr(memory, a[1])?,
                utimes: times,
                flags: AtFlags(a[3] as u32),
            })
        }
        316 => Some(Syscall::Renameat2 {
            olddfd: Fd(a[0] as i32),
            oldname: cstr(memory, a[1])?,
            newdfd: Fd(a[2] as i32),
            newname: cstr(memory, a[3])?,
            flags: RenameFlags(a[4] as u32),
        }),
        439 => Some(Syscall::Faccessat2 {
            dfd: Fd(a[0] as i32),
            filename: cstr(memory, a[1])?,
            mode: AccessMode(a[2] as u32),
            flags: AtFlags(a[3] as u32),
        }),
        452 => Some(Syscall::Fchmodat2 {
            dfd: Fd(a[0] as i32),
            filename: cstr(memory, a[1])?,
            mode: a[2] as u32,
            flags: AtFlags(a[3] as u32),
        }),
        332 => {
            let path = cstr(memory, a[1])?;
            let buffer = StatxPtr::new(memory.map(a[4], 256, false, true)?);
            Some(Syscall::Statx {
                dfd: Fd(a[0] as i32),
                filename: path,
                flags: AtFlags(a[2] as u32),
                mask: StatxMask(a[3] as u32),
                buffer,
            })
        }
        _ => None,
    };
    Ok(call)
}

const NATIVE_STATFS_BYTES: usize = 120;

/// WLK fills a local `Statfs64` (4-byte type, block size and name length); a fixup writes the
/// native x86_64 `struct statfs`, whose fields are all 8 bytes wide.
fn statfs_out(memory: &mut BridgeMemory, native: u64) -> io::Result<Statfs64Ptr> {
    if native == 0 {
        return Ok(Statfs64Ptr::new(0));
    }
    let addr = memory.map_scratch(vec![0; Statfs64::SIZE], true)?;
    memory.after(move |memory, raw| {
        let Some(wlk) = Statfs64::read_from(&memory.scratch(addr)) else {
            return -(libc::EIO as i64);
        };
        let bytes = native_statfs(&wlk);
        if crate::write_remote(memory.pid(), native, &bytes) {
            raw
        } else {
            -(libc::EFAULT as i64)
        }
    });
    Ok(Statfs64Ptr::new(addr))
}

fn native_statfs(wlk: &Statfs64) -> Vec<u8> {
    let mut out = Vec::with_capacity(NATIVE_STATFS_BYTES);
    for value in [u64::from(wlk.f_type), u64::from(wlk.f_bsize)] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    for value in [
        wlk.f_blocks,
        wlk.f_bfree,
        wlk.f_bavail,
        wlk.f_files,
        wlk.f_ffree,
    ] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    for value in wlk.f_fsid.val {
        out.extend_from_slice(&value.to_le_bytes());
    }
    for value in [wlk.f_namelen, wlk.f_frsize, wlk.f_flags]
        .into_iter()
        .chain(wlk.f_spare)
    {
        out.extend_from_slice(&u64::from(value).to_le_bytes());
    }
    out
}

/// A string argument that may be `NULL`, as `mount`'s source and type are for a remount.
fn optional_cstr(memory: &mut BridgeMemory, host_addr: u64) -> io::Result<Cstr> {
    if host_addr == 0 {
        Ok(Cstr::new(0))
    } else {
        cstr(memory, host_addr)
    }
}

fn cstr(memory: &mut BridgeMemory, host_addr: u64) -> io::Result<Cstr> {
    Ok(Cstr::new(memory.map(host_addr, PATH_BYTES, true, false)?))
}

fn readlinkat(
    memory: &mut BridgeMemory,
    dfd: Fd,
    path: u64,
    buffer: u64,
    requested: u64,
) -> io::Result<Syscall> {
    let count = crate::bounded_len(requested).min(i32::MAX as usize);
    let path = cstr(memory, path)?;
    let buffer = Buf::new(memory.map(buffer, count, false, true)?);
    Ok(Syscall::Readlinkat {
        dfd,
        pathname: path,
        buf: buffer,
        bufsiz: count as i32,
    })
}

const STAT_PATH_ADDR: u32 = 0x1000;
const STAT_OUT_ADDR: u32 = 0x2000;
const STATX_BYTES: usize = 256;

/// A `stat`-family request that needs WLK statx output converted to Linux x86_64 `struct stat`.
// TODO: Replace this adapter if the kernel exposes the native x86_64 `struct stat` ABI directly.
///
/// The bridge dispatches [`Self::syscall`] with [`Self::memory`] as the caller memory, then calls
/// [`Self::copy_back`] only when WLK returns success.
pub struct StatRequest {
    call: Syscall,
    memory: StatMemory,
    native_addr: u64,
    /// A native `statx`, whose `struct statx` is WLK's and is copied back unchanged.
    raw: bool,
}

impl StatRequest {
    pub fn syscall(&self) -> Syscall {
        self.call
    }

    pub fn memory(&self) -> &StatMemory {
        &self.memory
    }

    /// Convert the WLK statx result to the host Linux x86_64 `struct stat` and copy it to the
    /// original tracee pointer. `-EFAULT` indicates that the native output pointer was invalid.
    pub fn copy_back(&self) -> Result<(), i64> {
        let bytes = *self.memory.output.borrow();
        if self.raw {
            return if write_remote(self.memory.pid, self.native_addr, &bytes) {
                Ok(())
            } else {
                Err(-(libc::EFAULT as i64))
            };
        }
        let statx = Statx::read_from(&bytes).ok_or(-(libc::EIO as i64))?;
        let mut native: libc::stat = unsafe { std::mem::zeroed() };
        native.st_dev = libc::makedev(statx.stx_dev_major, statx.stx_dev_minor);
        native.st_ino = statx.stx_ino as libc::ino_t;
        native.st_nlink = statx.stx_nlink as libc::nlink_t;
        native.st_mode = statx.stx_mode as libc::mode_t;
        native.st_uid = statx.stx_uid;
        native.st_gid = statx.stx_gid;
        native.st_rdev = libc::makedev(statx.stx_rdev_major, statx.stx_rdev_minor);
        native.st_size = statx.stx_size as libc::off_t;
        native.st_blksize = statx.stx_blksize as libc::blksize_t;
        native.st_blocks = statx.stx_blocks as libc::blkcnt_t;
        native.st_atime = statx.stx_atime.tv_sec as libc::time_t;
        native.st_atime_nsec = i64::from(statx.stx_atime.tv_nsec);
        native.st_mtime = statx.stx_mtime.tv_sec as libc::time_t;
        native.st_mtime_nsec = i64::from(statx.stx_mtime.tv_nsec);
        native.st_ctime = statx.stx_ctime.tv_sec as libc::time_t;
        native.st_ctime_nsec = i64::from(statx.stx_ctime.tv_nsec);

        // SAFETY: `libc::stat` contains only integer fields on Linux x86_64. The value was
        // zero-initialized before assigning fields, so its padding is initialized as well.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                (&native as *const libc::stat).cast::<u8>(),
                std::mem::size_of::<libc::stat>(),
            )
        };
        if write_remote(self.memory.pid, self.native_addr, bytes) {
            Ok(())
        } else {
            Err(-(libc::EFAULT as i64))
        }
    }
}

/// Handle one Linux stat-family syscall through WLK and copy its result to native `struct stat`.
pub async fn handle_stat(
    request: Request,
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    trace: bool,
    program: &str,
) -> io::Result<Option<crate::platform::Action>> {
    let Some(stat) = translate_stat(request) else {
        return Ok(None);
    };
    let call = stat.syscall();
    let caller = Caller::new(task, stat.memory()).with_process_fork_allowed(false);
    let result = SyscallEntry(Dispatch).call(&caller, call, kernel).await;
    let mut raw = match result {
        Ok(value) => value.to_raw(),
        Err(error) => crate::signal::error_raw(&error),
    };
    if raw == 0 {
        task_links(request, kernel, task, memory, &stat).await;
    }
    if raw == 0
        && let Err(errno) = stat.copy_back()
    {
        raw = errno;
    }
    if trace {
        eprintln!("[wlk-native] {program}: {call:?} -> {raw}");
    }
    Ok(Some(crate::platform::Action::Return(raw)))
}

/// `stx_nlink`'s offset in WLK's `struct statx`.
const STATX_NLINK_OFFSET: usize = 16;
const PROC_SUPER_MAGIC: u32 = 0x9fa0;
const DT_DIR: u8 = 4;
const DIRENTS_BYTES: usize = 32768;

/// Linux counts a `/proc/<pid>/task` directory's links as two plus its threads, and Chromium's
/// sandbox helpers check that count; WLK's procfs reports two. For a procfs directory named
/// `task` (or such a descriptor) reported with two links, count its subdirectories through WLK
/// and report two plus that.
// TODO(native): remove once WLK's procfs reports Linux's link count itself
// (https://github.com/wasmerio/wasmer-next/pull/93).
async fn task_links(
    request: Request,
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    stat: &StatRequest,
) {
    let (dir_ino, dir_dev) = {
        let output = stat.memory.output.borrow();
        let Some(statx) = Statx::read_from(&*output) else {
            return;
        };
        if u32::from(statx.stx_mode) & libc::S_IFMT != libc::S_IFDIR || statx.stx_nlink != 2 {
            return;
        }
        (statx.stx_ino, (statx.stx_dev_major, statx.stx_dev_minor))
    };
    let (dfd, path) = match request.nr {
        4 | 6 => (Fd(libc::AT_FDCWD), Some(request.args[0])),
        5 => (Fd(request.args[0] as i32), None),
        262 | 332 => (Fd(request.args[0] as i32), Some(request.args[1])),
        _ => return,
    };
    let path = path.filter(|path| !empty_path(request.pid, *path));
    let name = match path {
        Some(path) => read_path(request.pid, path),
        // A descriptor's name is its WLK `/proc/self/fd` link.
        None => fd_link(kernel, task, memory, dfd).await,
    };
    {
        let Some(name) = name else {
            return;
        };
        let mut trimmed = name.as_slice();
        while let Some(rest) = trimmed.strip_suffix(b"/") {
            trimmed = rest;
        }
        if !(trimmed == b"task" || trimmed.ends_with(b"/task")) {
            return;
        }
    }
    // A path is opened to read the directory; the calls after the open are bound to the slot
    // it captured, so a guest thread replacing that descriptor number meanwhile is not touched.
    let (fd, opened) = match path {
        None => (dfd, false),
        Some(path) => {
            let Ok(filename) = cstr(memory, path) else {
                return;
            };
            let open = Syscall::Openat {
                dfd,
                filename,
                flags: OpenFlags::O_RDONLY | OpenFlags::O_DIRECTORY | OpenFlags::O_CLOEXEC,
                mode: 0,
            };
            let unbound = Caller::new(task, &*memory).with_process_fork_allowed(false);
            match SyscallEntry(Dispatch).call(&unbound, open, kernel).await {
                Ok(fd) => (Fd(fd.to_raw() as i32), true),
                Err(_) => return,
            }
        }
    };
    let Ok(set) = kernel.snapshot_descriptors(task, &[fd]) else {
        return;
    };
    if !set.get(fd).is_some_and(|slot| slot.present) {
        return;
    }
    let Ok(dirents) = memory.map_scratch(vec![0; DIRENTS_BYTES], true) else {
        return;
    };
    let Ok(fs_out) = memory.map_scratch(vec![0; Statfs64::SIZE], true) else {
        return;
    };
    let Ok(statx_out) = memory.map_scratch(vec![0; STATX_BYTES], true) else {
        return;
    };
    let Ok(empty) = memory.map_local(vec![0; 256]) else {
        return;
    };
    let caller = Caller::new(task, &*memory)
        .with_descriptors(&set)
        .with_process_fork_allowed(false);
    let call = |call| SyscallEntry(Dispatch).call(&caller, call, kernel);
    let count = async {
        // The captured file must be the directory the stat described, and on procfs.
        let same = call(Syscall::Statx {
            dfd: fd,
            filename: Cstr::new(empty),
            flags: AtFlags::AT_EMPTY_PATH,
            mask: StatxMask::STATX_INO,
            buffer: StatxPtr::new(statx_out),
        })
        .await
        .is_ok()
            && Statx::read_from(&memory.scratch(statx_out)).is_some_and(|statx| {
                (statx.stx_ino, (statx.stx_dev_major, statx.stx_dev_minor)) == (dir_ino, dir_dev)
            });
        let procfs = same
            && call(Syscall::Fstatfs64 {
                fd,
                sz: Statfs64::SIZE as u32,
                buf: Statfs64Ptr::new(fs_out),
            })
            .await
            .is_ok()
            && Statfs64::read_from(&memory.scratch(fs_out))
                .is_some_and(|fs| fs.f_type == PROC_SUPER_MAGIC);
        if !procfs {
            return None;
        }
        let mut threads = 0u32;
        loop {
            let read = Syscall::Getdents64 {
                fd,
                dirent: LinuxDirent64Ptr::new(dirents),
                count: DIRENTS_BYTES as u32,
            };
            let read = call(read).await.ok()?.to_raw() as usize;
            if read == 0 {
                return Some(threads);
            }
            // linux_dirent64: ino (8), off (8), reclen (2), type (1), name.
            let bytes = memory.scratch(dirents);
            let mut at = 0;
            while at + 19 < read.min(bytes.len()) {
                let reclen = u16::from_ne_bytes([bytes[at + 16], bytes[at + 17]]) as usize;
                let name = &bytes[at + 19..(at + reclen).min(bytes.len())];
                let name = &name[..name
                    .iter()
                    .position(|byte| *byte == 0)
                    .unwrap_or(name.len())];
                if bytes[at + 18] == DT_DIR && name != b"." && name != b".." {
                    threads += 1;
                }
                if reclen == 0 {
                    break;
                }
                at += reclen;
            }
        }
    }
    .await;
    if opened {
        let _ = call(Syscall::Close { fd }).await;
    }
    if let Some(threads) = count {
        let links = (2 + threads).to_le_bytes();
        stat.memory.output.borrow_mut()[STATX_NLINK_OFFSET..STATX_NLINK_OFFSET + 4]
            .copy_from_slice(&links);
    }
}

async fn fd_link(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    fd: Fd,
) -> Option<Vec<u8>> {
    let mut link = format!("/proc/self/fd/{}", fd.0).into_bytes();
    link.resize(256, 0);
    let link = memory.map_local(link).ok()?;
    let out = memory.map_scratch(vec![0; PATH_BYTES], true).ok()?;
    let caller = Caller::new(task, &*memory).with_process_fork_allowed(false);
    let readlink = Syscall::Readlinkat {
        dfd: Fd(libc::AT_FDCWD),
        pathname: Cstr::new(link),
        buf: Buf::new(out),
        bufsiz: PATH_BYTES as i32,
    };
    let len = SyscallEntry(Dispatch)
        .call(&caller, readlink, kernel)
        .await
        .ok()?
        .to_raw();
    let mut name = memory.scratch(out);
    name.truncate(usize::try_from(len).ok()?);
    Some(name)
}

fn empty_path(pid: libc::pid_t, path: u64) -> bool {
    let mut first = [0u8; 1];
    path == 0 || (read_remote(pid, path, &mut first) && first[0] == 0)
}

fn read_path(pid: libc::pid_t, path: u64) -> Option<Vec<u8>> {
    let mut name = [0u8; PATH_BYTES];
    let mut len = PATH_BYTES;
    while len >= 64 && !read_remote(pid, path, &mut name[..len]) {
        len /= 2;
    }
    let end = name[..len].iter().position(|byte| *byte == 0)?;
    Some(name[..end].to_vec())
}

/// Return a stat-family call that requires native `struct stat` result conversion.
pub fn translate_stat(request: Request) -> Option<StatRequest> {
    let a = request.args;
    let at_fdcwd = Fd(libc::AT_FDCWD);
    let (dfd, path, flags, native_addr) = match request.nr {
        4 => (at_fdcwd, Some(a[0]), AtFlags(0), a[1]), // stat
        5 => (
            Fd(a[0] as i32),
            None,
            AtFlags(libc::AT_EMPTY_PATH as u32),
            a[1],
        ), // fstat
        6 => (
            at_fdcwd,
            Some(a[0]),
            AtFlags(libc::AT_SYMLINK_NOFOLLOW as u32),
            a[1],
        ), // lstat
        262 => (Fd(a[0] as i32), Some(a[1]), AtFlags(a[3] as u32), a[2]), // newfstatat
        332 => (Fd(a[0] as i32), Some(a[1]), AtFlags(a[2] as u32), a[4]), // statx
        _ => return None,
    };
    let raw = request.nr == libc::SYS_statx;
    if raw && native_addr == 0 {
        return None;
    }

    let call = Syscall::Statx {
        dfd,
        filename: Cstr::new(STAT_PATH_ADDR),
        flags,
        // STATX_BASIC_STATS, or what a native statx asks for.
        mask: StatxMask(if raw { a[3] as u32 } else { 0x7ff }),
        buffer: StatxPtr::new(STAT_OUT_ADDR),
    };
    Some(StatRequest {
        call,
        memory: StatMemory {
            pid: request.pid,
            path_host: path,
            output: RefCell::new([0; STATX_BYTES]),
        },
        native_addr,
        raw,
    })
}

/// The small address space used for a single statx translation. Paths are read from the stopped
/// tracee; the statx result is kept locally until it is converted back to native `struct stat`.
pub struct StatMemory {
    pid: libc::pid_t,
    path_host: Option<u64>,
    output: RefCell<[u8; STATX_BYTES]>,
}

impl UserMemory for StatMemory {
    fn read<'a>(&'a self, addr: u32, bytes: &'a mut [u8]) -> LocalFuture<'a, Result<(), Fault>> {
        Box::pin(async move {
            if bytes.is_empty() {
                return Ok(());
            }
            let start = addr as u64;
            let end = start.checked_add(bytes.len() as u64).ok_or(Fault)?;
            if start >= u64::from(STAT_PATH_ADDR)
                && end <= u64::from(STAT_PATH_ADDR) + PATH_BYTES as u64
            {
                let Some(host) = self.path_host else {
                    bytes.fill(0);
                    return Ok(());
                };
                let remote = host
                    .checked_add(start - u64::from(STAT_PATH_ADDR))
                    .ok_or(Fault)?;
                return read_remote(self.pid, remote, bytes)
                    .then_some(())
                    .ok_or(Fault);
            }
            let out_start = u64::from(STAT_OUT_ADDR);
            if start >= out_start && end <= out_start + STATX_BYTES as u64 {
                let output = self.output.borrow();
                let offset = (start - out_start) as usize;
                bytes.copy_from_slice(output.get(offset..offset + bytes.len()).ok_or(Fault)?);
                return Ok(());
            }
            Err(Fault)
        })
    }

    fn write<'a>(&'a self, addr: u32, bytes: &'a [u8]) -> LocalFuture<'a, Result<(), Fault>> {
        Box::pin(async move {
            if bytes.is_empty() {
                return Ok(());
            }
            let start = u64::from(addr);
            let end = start.checked_add(bytes.len() as u64).ok_or(Fault)?;
            let out_start = u64::from(STAT_OUT_ADDR);
            if start < out_start || end > out_start + STATX_BYTES as u64 {
                return Err(Fault);
            }
            let mut output = self.output.borrow_mut();
            let offset = (start - out_start) as usize;
            output
                .get_mut(offset..offset + bytes.len())
                .ok_or(Fault)?
                .copy_from_slice(bytes);
            Ok(())
        })
    }

    fn size(&self) -> LocalFuture<'_, u64> {
        Box::pin(async { (STAT_OUT_ADDR + STATX_BYTES as u32) as u64 })
    }

    fn grow(&self, _pages: u32) -> LocalFuture<'_, Option<u64>> {
        Box::pin(async { None })
    }
}

fn read_remote(pid: libc::pid_t, address: u64, bytes: &mut [u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let local = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: bytes.len(),
    };
    let remote = libc::iovec {
        iov_base: address as usize as *mut libc::c_void,
        iov_len: bytes.len(),
    };
    unsafe { libc::process_vm_readv(pid, &local, 1, &remote, 1, 0) == bytes.len() as isize }
}

fn write_remote(pid: libc::pid_t, address: u64, bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let local = libc::iovec {
        iov_base: bytes.as_ptr().cast_mut().cast(),
        iov_len: bytes.len(),
    };
    let remote = libc::iovec {
        iov_base: address as usize as *mut libc::c_void,
        iov_len: bytes.len(),
    };
    unsafe { libc::process_vm_writev(pid, &local, 1, &remote, 1, 0) == bytes.len() as isize }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_statfs_matches_the_x86_64_layout() {
        let mut wlk = Statfs64::ZERO;
        wlk.f_type = 0xef53;
        wlk.f_bsize = 4096;
        wlk.f_blocks = 10;
        wlk.f_fsid.val = [1, 2];
        wlk.f_namelen = 255;
        let bytes = native_statfs(&wlk);
        assert_eq!(bytes.len(), std::mem::size_of::<libc::statfs>());
        let native: libc::statfs = unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast()) };
        assert_eq!(native.f_type, 0xef53);
        assert_eq!(native.f_bsize, 4096);
        assert_eq!(native.f_blocks, 10);
        assert_eq!(native.f_namelen, 255);
    }
}
