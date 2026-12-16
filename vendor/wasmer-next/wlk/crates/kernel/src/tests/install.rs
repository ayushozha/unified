//! `Kernel::install_file`: the embedder's own open files in a task's descriptor table.

use wlk_abi::{FcntlCmd, SealFlags};
use wlk_vfs::{NewKind, NewNode};

use super::{
    ipc::{errno, get, machine, put},
    *,
};

/// An unnamed file on a kernel-internal memory filesystem, open for reading and writing.
fn embedder_file(kernel: &Kernel) -> wlk_vfs::File {
    let clock = Arc::new(HostClock(kernel.host.clone()));
    let mount = kernel
        .vfs()
        .kern_mount(Arc::new(MemFs::new(clock, 0o755, 0, 0)));
    let new = NewNode {
        umask: 0,
        kind: NewKind::Regular,
        mode: 0o600,
        uid: 0,
        gid: 0,
        task: 0,
        quota_exempt: true,
    };
    block_on(
        kernel
            .vfs()
            .open_unnamed(&mount, b"embedder", &new, SealFlags::empty()),
    )
    .unwrap()
}

#[test]
fn an_installed_file_takes_the_lowest_descriptor_and_moves_bytes() {
    let (kernel, task, memory) = machine();
    let caller = Caller::new(task, &memory);
    let flags = OpenFlags::O_RDWR | OpenFlags::O_CLOEXEC | OpenFlags::O_NONBLOCK;
    let fd = kernel
        .install_file(task, embedder_file(&kernel), flags)
        .unwrap();
    assert_eq!(fd, Fd(3), "0, 1 and 2 are the task's stdio");

    put(&memory, 0x100, b"installed");
    assert_eq!(
        block_on(kernel.pwrite64(&caller, fd, UserSlice::new(0x100, 9), 0)),
        Ok(9)
    );
    assert_eq!(
        block_on(kernel.pread64(&caller, fd, UserSliceMut::new(0x200, 9), 0)),
        Ok(9)
    );
    assert_eq!(get(&memory, 0x200, 9), b"installed");

    let fd_flags = block_on(kernel.fcntl64(&caller, fd, FcntlCmd::F_GETFD, 0)).unwrap();
    assert_eq!(fd_flags, 1, "FD_CLOEXEC");
    let status = block_on(kernel.fcntl64(&caller, fd, FcntlCmd::F_GETFL, 0)).unwrap() as u32;
    assert_eq!(status & OpenFlags::O_ACCMODE.0, OpenFlags::O_RDWR.0);
    assert_ne!(status & OpenFlags::O_NONBLOCK.0, 0);
}

#[test]
fn an_installed_read_only_file_refuses_writes() {
    let (kernel, task, memory) = machine();
    let caller = Caller::new(task, &memory);
    let fd = kernel
        .install_file(task, embedder_file(&kernel), OpenFlags::O_RDONLY)
        .unwrap();
    let fd_flags = block_on(kernel.fcntl64(&caller, fd, FcntlCmd::F_GETFD, 0)).unwrap();
    assert_eq!(fd_flags, 0);
    assert_eq!(
        errno(block_on(kernel.pwrite64(
            &caller,
            fd,
            UserSlice::new(0x100, 1),
            0
        ))),
        Errno::EBADF
    );
    let next = kernel
        .install_file(task, embedder_file(&kernel), OpenFlags::O_RDWR)
        .unwrap();
    assert_eq!(next, Fd(fd.0 + 1));
}

#[test]
fn installing_into_an_unknown_task_fails_with_esrch() {
    let (kernel, _, _) = machine();
    assert_eq!(
        kernel.install_file(TaskId(u32::MAX), embedder_file(&kernel), OpenFlags::O_RDWR),
        Err(Errno::ESRCH)
    );
}
