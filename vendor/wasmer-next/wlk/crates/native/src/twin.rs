//! Host twins of WLK files on the root or a volume.
//!
//! WLK serves the files under `--root` and the volumes through its host-backed VFS, so each
//! such file is also a host file. A few uses need that host file itself: a writable
//! `MAP_SHARED` mapping, which Linux must back with the file's own pages, and a descriptor
//! passed to a host program. The twin is the same host file, opened by the supervisor from the
//! guest path WLK reports for the descriptor and checked to be the same inode.
//!
//! Shared-memory files under `/dev/shm` are created, unlinked and only then mapped (glibc's
//! `shm_open`, Chromium's shared memory regions), so their WLK descriptors become host objects
//! ([`crate::hostfd`]) as they are opened, while the path still names them: their mappings,
//! `fstat` and descriptor passing then work like a memfd's, from any process.

use std::{
    ffi::{CString, OsStr},
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
};

use wlk_abi::{AtFlags, Cstr, FcntlCmd, Fd, OpenFlags, Statx, StatxMask, StatxPtr};
use wlk_kernel::{Dispatch, Kernel, SyscallEntry};
use wlk_syscalls::{Caller, Control, Layer, Syscall, TaskId};

use crate::{BridgeMemory, hostfd};

/// `wlk-vfs-host` reports host inode numbers below `1 << 48` with the index of the host
/// device above them, and numbers it cannot fold from a counter at `1 << 63`.
const FOLDED_INO: u64 = (1 << 48) - 1;
const COUNTED_INO: u64 = 1 << 63;

/// Where shared-memory files live.
const SHM: &[u8] = b"/dev/shm/";

/// A WLK descriptor's host file.
pub(crate) struct Twin {
    pub fd: OwnedFd,
    /// The guest path WLK reports for the descriptor.
    pub path: Vec<u8>,
    /// The WLK descriptor's status flags (`F_GETFL`).
    pub status: OpenFlags,
}

/// The host file behind WLK descriptor `fd`, opened with the descriptor's access mode: `None`
/// unless it is a regular file of the root or a volume that still has the path WLK reports.
pub(crate) async fn open(
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
    fd: Fd,
) -> Option<Twin> {
    if fd.0 < 0 {
        return None;
    }
    let set = kernel.snapshot_descriptors(task, &[fd]).ok()?;
    if !set.get(fd)?.present {
        return None;
    }
    let mut local = BridgeMemory::new(memory.pid(), memory.tgid() as u64, memory.aliases());
    // WLK reads a path in blocks, so the buffer is larger than the NUL-terminated link.
    let mut link = format!("/proc/self/fd/{}", fd.0).into_bytes();
    link.resize(256, 0);
    let link = local.map_local(link).ok()?;
    let empty = local.map_local(vec![0; 256]).ok()?;
    let target = local.map_scratch(vec![0; 4096], true).ok()?;
    let out = local.map_scratch(vec![0; 256], true).ok()?;
    // The calls on the descriptor are bound to the captured slot, so they describe one file.
    let caller = Caller::new(task, &local)
        .with_descriptors(&set)
        .with_process_fork_allowed(false);
    let statx = Syscall::Statx {
        dfd: fd,
        filename: Cstr::new(empty),
        flags: AtFlags::AT_EMPTY_PATH,
        mask: StatxMask::STATX_TYPE | StatxMask::STATX_INO,
        buffer: StatxPtr::new(out),
    };
    SyscallEntry(Dispatch)
        .call(&caller, statx, kernel)
        .await
        .ok()?;
    let statx = <Statx as wlk_abi::GuestLayout>::read_from(&local.scratch(out))?;
    if u32::from(statx.stx_mode) & libc::S_IFMT != libc::S_IFREG || statx.stx_ino >= COUNTED_INO {
        return None;
    }
    let status = SyscallEntry(Dispatch)
        .call(
            &caller,
            Syscall::Fcntl64 {
                fd,
                cmd: FcntlCmd::F_GETFL,
                arg: 0,
            },
            kernel,
        )
        .await
        .ok()?;
    let status = OpenFlags(status.to_raw() as u32);
    let readlink = Syscall::Readlinkat {
        dfd: Fd(libc::AT_FDCWD),
        pathname: Cstr::new(link),
        buf: wlk_abi::Buf::new(target),
        bufsiz: 4096,
    };
    // Path resolution needs the whole table (`AT_FDCWD`), so this one is not bound to the
    // slot; the inode check below catches a slot reused meanwhile.
    let unbound = Caller::new(task, &local).with_process_fork_allowed(false);
    let len = SyscallEntry(Dispatch)
        .call(&unbound, readlink, kernel)
        .await
        .ok()?
        .to_raw();
    let mut path = local.scratch(target);
    path.truncate(usize::try_from(len).ok()?);
    // A chrooted task's paths are below its own root, which the mapping does not know.
    if !crate::hostsock::at_global_root(kernel, task, memory).await {
        return None;
    }
    let (base, rest) = crate::hostsock::host_dir(&path)?;
    let access = (status & OpenFlags::O_ACCMODE).0 as i32;
    let twin = open_beneath(base, &rest, access)?;
    let raw = twin.as_raw_fd();
    // SAFETY: fstat fills the zeroed struct for a live descriptor.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(raw, &mut stat) } != 0
        || stat.st_mode & libc::S_IFMT != libc::S_IFREG
        || stat.st_ino != statx.stx_ino & FOLDED_INO
    {
        // The path names another file now.
        return None;
    }
    Some(Twin {
        fd: twin,
        path,
        status,
    })
}

/// `struct open_how` of `openat2`.
#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

const RESOLVE_NO_MAGICLINKS: u64 = 0x02;
const RESOLVE_NO_SYMLINKS: u64 = 0x04;
const RESOLVE_BENEATH: u64 = 0x08;

/// Open `rest` below open host directory `dir` with `access`, refusing symlinks and `..` on the
/// way: WLK reports a path with its symlinks resolved, so a symlink there was put in after
/// WLK's open and could lead outside the root.
fn open_beneath(dir: std::os::fd::RawFd, rest: &[u8], access: i32) -> Option<OwnedFd> {
    let rest = CString::new(rest).ok()?;
    let how = OpenHow {
        flags: (access | libc::O_NOFOLLOW | libc::O_NOCTTY | libc::O_CLOEXEC) as u64,
        mode: 0,
        resolve: RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS,
    };
    // SAFETY: a live directory descriptor, a NUL-terminated path and an `open_how` of the size
    // passed; the result is owned below.
    let raw = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            dir,
            rest.as_ptr(),
            &how as *const OpenHow,
            std::mem::size_of::<OpenHow>(),
        )
    };
    // SAFETY: openat2 returned a new descriptor only this supervisor owns.
    (raw >= 0).then(|| unsafe { OwnedFd::from_raw_fd(raw as i32) })
}

/// Turn a WLK descriptor that the caller just opened under `/dev/shm` into a host object on the
/// same descriptor number. Anything else, or a file without a twin, stays a WLK file.
pub(crate) async fn adopt_shm(kernel: &Kernel, task: TaskId, memory: &BridgeMemory, fd: Fd) {
    let Some(twin) = open(kernel, task, memory, fd).await else {
        return;
    };
    if !twin.path.starts_with(SHM) || OsStr::from_bytes(&twin.path[SHM.len()..]).is_empty() {
        return;
    }
    let caller = Caller::new(task, memory).with_process_fork_allowed(false);
    let cloexec = SyscallEntry(Dispatch)
        .call(
            &caller,
            Syscall::Fcntl64 {
                fd,
                cmd: FcntlCmd::F_GETFD,
                arg: 0,
            },
            kernel,
        )
        .await
        .is_ok_and(|flags| flags.to_raw() & i64::from(libc::FD_CLOEXEC) != 0);
    let mut flags = twin.status & OpenFlags::O_NONBLOCK;
    if cloexec {
        flags |= OpenFlags::O_CLOEXEC;
    }
    let _ = hostfd::materialize(
        kernel,
        task,
        memory,
        twin.fd,
        hostfd::Kind::File,
        Some(fd),
        flags,
    )
    .await;
}

/// Whether native request `request` opens a descriptor by a path that may be under
/// `/dev/shm`, for [`adopt_shm`]: absolute paths elsewhere (most opens) are not looked at.
pub(crate) fn may_open_shm(request: crate::platform::Request) -> bool {
    let path = match request.nr {
        libc::SYS_open | libc::SYS_creat => request.args[0],
        libc::SYS_openat | libc::SYS_openat2 => request.args[1],
        _ => return false,
    };
    let mut prefix = [0u8; 9];
    if !crate::read_remote(request.pid, path, &mut prefix) {
        // A path shorter than the prefix at the end of a mapping; WLK resolved it already.
        return true;
    }
    prefix[0] != b'/' || prefix.starts_with(b"/dev/") || prefix.starts_with(b"/run/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twins_open_only_plain_paths_below_their_directory() {
        let base = std::env::temp_dir().join(format!("wlk-twin-{}", std::process::id()));
        let outside = base.with_extension("outside");
        std::fs::create_dir_all(base.join("dir")).unwrap();
        std::fs::write(&outside, b"secret").unwrap();
        std::fs::write(base.join("dir/file"), b"data").unwrap();
        std::os::unix::fs::symlink(&outside, base.join("link")).unwrap();
        std::os::unix::fs::symlink(base.join("dir"), base.join("dirlink")).unwrap();
        let dir = std::fs::File::open(&base).unwrap();
        let open = |rest: &[u8]| open_beneath(dir.as_raw_fd(), rest, libc::O_RDONLY).is_some();
        assert!(open(b"dir/file"));
        assert!(!open(b"link"), "a symlink to a file outside");
        assert!(!open(b"dirlink/file"), "a symlinked directory on the way");
        let mut escape = b"../".to_vec();
        escape.extend_from_slice(outside.file_name().unwrap().as_bytes());
        assert!(!open(&escape), "`..` out of the directory");
        std::fs::remove_dir_all(&base).unwrap();
        std::fs::remove_file(&outside).unwrap();
    }
}
