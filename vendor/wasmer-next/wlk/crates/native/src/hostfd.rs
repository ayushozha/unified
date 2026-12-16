//! Host objects behind WLK descriptors (design D1 of the native GUI plan).
//!
//! A host memfd or a connected host socket becomes a WLK file by opening it through the hostfs
//! mount ([`crate::hostfs`]): WLK then owns its descriptor number, `dup`, `close`, fork
//! inheritance and `CLOEXEC`, and polls it like any file. The registry keeps the host
//! descriptor; an epoll thread wakes WLK pollers when it becomes ready. The adapter recognises
//! such descriptors with [`identify`] and serves the calls WLK cannot (socket messages with
//! descriptors, shared mappings) on the host descriptor.

use std::{
    collections::HashMap,
    os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd},
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
    },
};

use wlk_abi::{AtFlags, Cstr, Fd, OpenFlags, Statx, StatxMask, StatxPtr};
use wlk_kernel::{Dispatch, Kernel, SyscallEntry};
use wlk_syscalls::{Caller, Layer, Syscall, TaskId};
use wlk_wait::{PollMask, WaitQueue};

use crate::BridgeMemory;

/// What a host object is, which decides how the adapter serves it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    /// A connected host socket.
    Socket,
    /// A host memfd or another regular host file.
    File,
    /// A pipe or another non-seekable host file, which moves bytes without a position.
    Stream,
}

/// The kind a host descriptor is, by its file type.
pub(crate) fn kind_of(fd: RawFd) -> Kind {
    // SAFETY: fstat fills the zeroed struct for a live descriptor.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return Kind::Stream;
    }
    match stat.st_mode & libc::S_IFMT {
        libc::S_IFSOCK => Kind::Socket,
        libc::S_IFREG => Kind::File,
        _ => Kind::Stream,
    }
}

/// A non-blocking description of a stream's host file for the supervisor's own I/O, opened
/// through `/proc/self/fd`, so the original (which host programs may share) keeps its flags.
/// `None` when the file cannot be reopened (an eventfd, a FIFO without a reader).
fn nonblocking_reopen(fd: RawFd) -> Option<OwnedFd> {
    // SAFETY: F_GETFL on a live descriptor.
    let access = unsafe { libc::fcntl(fd, libc::F_GETFL) } & libc::O_ACCMODE;
    let path = std::ffi::CString::new(format!("/proc/self/fd/{fd}")).ok()?;
    // SAFETY: a NUL-terminated path; the result is owned below.
    let reopened =
        unsafe { libc::open(path.as_ptr(), access | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    // SAFETY: open returned a new descriptor only this supervisor owns.
    (reopened >= 0).then(|| unsafe { OwnedFd::from_raw_fd(reopened) })
}

pub(crate) struct HostObject {
    pub id: u64,
    pub kind: Kind,
    fd: OwnedFd,
    /// A stream's non-blocking description for the supervisor's reads and writes.
    io: Option<OwnedFd>,
    /// Woken with the host readiness the epoll thread sees.
    pub queue: WaitQueue,
    /// A device (a character device such as a DRM render node) or an anonymous-inode file
    /// (a dma-buf, a sync_file): its `ioctl`s and mappings run natively on a copy of the host
    /// descriptor in the tracee ([`crate::device`]), and it is never reopened, since a reopen
    /// would be another open file.
    pub device: bool,
}

/// Whether host descriptor `fd` takes the native `ioctl` and mapping path: a DRM device or a
/// device allowed with `--host-device`, or a GPU buffer or fence (a dma-buf, a sync_file, a
/// DRM syncobj). Other devices and anonymous-inode files a host program may pass (an input
/// device, a pidfd, a userfaultfd) stay ordinary host objects, whose `ioctl`s WLK refuses.
fn is_device(fd: RawFd) -> bool {
    // SAFETY: fstat fills the zeroed struct for a live descriptor.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return false;
    }
    if stat.st_mode & libc::S_IFMT == libc::S_IFCHR {
        let (major, minor) = (libc::major(stat.st_rdev), libc::minor(stat.st_rdev));
        return crate::device::passes(major, minor);
    }
    std::fs::read_link(format!("/proc/self/fd/{fd}")).is_ok_and(|link| {
        let link = link.as_os_str().as_encoded_bytes();
        // dma-bufs live on their own pseudo filesystem ("/dmabuf:<name>"; older kernels used
        // an anonymous inode).
        link.starts_with(b"/dmabuf:")
            || matches!(
                link,
                b"anon_inode:dmabuf" | b"anon_inode:sync_file" | b"anon_inode:syncobj_file"
            )
    })
}

impl HostObject {
    /// The descriptor host programs get, and the one to `fstat` or map.
    pub(crate) fn raw(&self) -> RawFd {
        self.fd.as_raw_fd()
    }

    /// The descriptor the supervisor reads and writes; for a stream that could not be
    /// reopened, callers check readiness first so the call does not block.
    pub(crate) fn io_raw(&self) -> RawFd {
        self.io.as_ref().unwrap_or(&self.fd).as_raw_fd()
    }

    /// Whether a read or write on [`Self::io_raw`] could block the supervisor.
    pub(crate) fn may_block(&self) -> bool {
        self.kind == Kind::Stream && self.io.is_none()
    }

    /// Whether the host file reports `events` now.
    pub(crate) fn ready(&self, events: i16) -> bool {
        let mut pollfd = libc::pollfd {
            fd: self.io_raw(),
            events,
            revents: 0,
        };
        // SAFETY: one valid pollfd and a zero timeout.
        unsafe { libc::poll(&mut pollfd, 1, 0) > 0 }
    }

    /// `O_RDONLY`, `O_WRONLY` or `O_RDWR`, as the host descriptor was opened.
    pub(crate) fn access_mode(&self) -> i32 {
        // SAFETY: F_GETFL on a live descriptor.
        let flags = unsafe { libc::fcntl(self.raw(), libc::F_GETFL) };
        if flags < 0 {
            libc::O_RDONLY
        } else {
            flags & libc::O_ACCMODE
        }
    }

    /// The host descriptor's readiness, as `poll` reports it.
    pub(crate) fn readiness(&self) -> PollMask {
        let mut pollfd = libc::pollfd {
            fd: self.raw(),
            events: libc::POLLIN | libc::POLLOUT | libc::POLLPRI | libc::POLLRDHUP,
            revents: 0,
        };
        // SAFETY: one valid pollfd and a zero timeout.
        unsafe { libc::poll(&mut pollfd, 1, 0) };
        PollMask(pollfd.revents as u16 as u32)
    }
}

impl Drop for HostObject {
    fn drop(&mut self) {
        let registry = registry();
        // SAFETY: removing a descriptor this object owns from the registry's epoll set.
        unsafe {
            libc::epoll_ctl(
                registry.epoll.as_raw_fd(),
                libc::EPOLL_CTL_DEL,
                self.raw(),
                std::ptr::null_mut(),
            );
        }
        registry.lock().objects.remove(&self.id);
    }
}

#[derive(Default)]
struct Objects {
    /// Every live object; the open WLK files hold them.
    objects: HashMap<u64, Weak<HostObject>>,
}

pub(crate) struct Registry {
    state: Mutex<Objects>,
    next: AtomicU64,
    epoll: OwnedFd,
    /// hostfs, mounted outside the guest's tree, which no guest path reaches.
    mount: OnceLock<Arc<wlk_vfs::Mount>>,
}

impl Registry {
    fn lock(&self) -> std::sync::MutexGuard<'_, Objects> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn set_mount(&self, mount: Arc<wlk_vfs::Mount>) {
        let _ = self.mount.set(mount);
    }

    pub(crate) fn mount(&self) -> Option<&Arc<wlk_vfs::Mount>> {
        self.mount.get()
    }

    /// Whether any host object exists, so that descriptor checks can be skipped otherwise.
    pub(crate) fn is_empty(&self) -> bool {
        self.lock().objects.is_empty()
    }

    /// Register a host descriptor; its hostfs file is opened by [`materialize`].
    pub(crate) fn register(&self, fd: OwnedFd, kind: Kind) -> Arc<HostObject> {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let device = is_device(fd.as_raw_fd());
        let io = (kind == Kind::Stream && !device)
            .then(|| nonblocking_reopen(fd.as_raw_fd()))
            .flatten();
        let object = Arc::new(HostObject {
            id,
            kind,
            fd,
            io,
            queue: WaitQueue::new(),
            device,
        });
        let mut event = libc::epoll_event {
            events: (libc::EPOLLIN
                | libc::EPOLLOUT
                | libc::EPOLLPRI
                | libc::EPOLLRDHUP
                | libc::EPOLLET) as u32,
            u64: id,
        };
        // SAFETY: adding a live descriptor to the registry's epoll set.
        unsafe {
            libc::epoll_ctl(
                self.epoll.as_raw_fd(),
                libc::EPOLL_CTL_ADD,
                object.raw(),
                &mut event,
            );
        }
        self.lock().objects.insert(id, Arc::downgrade(&object));
        object
    }

    pub(crate) fn get(&self, id: u64) -> Option<Arc<HostObject>> {
        self.lock().objects.get(&id)?.upgrade()
    }

    fn watch(&self) {
        loop {
            self.wake_ready(-1);
        }
    }

    /// Wake the objects whose readiness changed, without waiting: the watcher thread does
    /// so too, but a little later, and Linux reports a pipe readable as soon as it is written.
    /// The set is edge-triggered, so each change wakes once, here or in the watcher.
    pub(crate) fn settle(&self) {
        if !self.is_empty() {
            while self.wake_ready(0) == 64 {}
        }
    }

    fn wake_ready(&self, timeout: i32) -> usize {
        let mut events = [libc::epoll_event { events: 0, u64: 0 }; 64];
        // SAFETY: a valid epoll descriptor and event buffer.
        let count = unsafe {
            libc::epoll_wait(
                self.epoll.as_raw_fd(),
                events.as_mut_ptr(),
                events.len() as i32,
                timeout,
            )
        };
        let count = count.max(0) as usize;
        for event in events.iter().take(count) {
            let (id, mask) = (event.u64, event.events);
            if let Some(object) = self.get(id) {
                object.queue.wake(PollMask(mask));
            }
        }
        count
    }
}

pub(crate) fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        // SAFETY: epoll_create1 returns a new descriptor this registry owns.
        let epoll = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        assert!(
            epoll >= 0,
            "epoll_create1 failed for the host object registry"
        );
        let created = Registry {
            state: Mutex::default(),
            next: AtomicU64::new(0),
            // SAFETY: a freshly created descriptor owned by nothing else.
            epoll: unsafe { OwnedFd::from_raw_fd(epoll) },
            mount: OnceLock::new(),
        };
        // The thread waits for this initialisation to finish before it watches.
        std::thread::Builder::new()
            .name("wlk-host-poll".into())
            .spawn(|| registry().watch())
            .expect("spawn the host object poll thread");
        created
    })
}

fn dispatch_raw(result: wlk_syscalls::SysResult<wlk_syscalls::SyscallRet>) -> i64 {
    match result {
        Ok(value) => value.to_raw(),
        Err(error) => crate::signal::error_raw(&error),
    }
}

/// Give `fd` a WLK descriptor: hostfs, mounted outside the guest's tree, opens a file for it
/// with the host descriptor's access mode, which WLK installs in `task` (then moved to
/// `target` when one is given). No guest path is involved, so a task that chrooted, pivoted
/// its root or entered new namespaces gets host objects like any other. Returns the WLK
/// descriptor or a negative errno.
pub(crate) async fn materialize(
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
    fd: OwnedFd,
    kind: Kind,
    target: Option<Fd>,
    flags: OpenFlags,
) -> i64 {
    let registry = registry();
    let Some(mount) = registry.mount().cloned() else {
        return -(libc::ENOSYS as i64);
    };
    let object = registry.register(fd, kind);
    // The WLK file allows what the host descriptor allows, no more.
    let access = OpenFlags(object.access_mode() as u32);
    let mode = flags & (OpenFlags::O_CLOEXEC | OpenFlags::O_NONBLOCK);
    let path = mount.pseudo_path(crate::hostfs::node(object), b"wlk-host");
    let cred = wlk_vfs::Cred::root();
    let root = kernel.vfs().root();
    let cx = wlk_vfs::Ctx {
        cred: &cred,
        root: &root,
        umask: 0,
        task: 0,
        leases: None,
    };
    let opened = match kernel
        .vfs()
        .dentry_open_nonotify(&cx, path, access | (mode & OpenFlags::O_NONBLOCK))
        .await
    {
        Ok(file) => match kernel.install_file(task, file, access | mode) {
            Ok(fd) => i64::from(fd.0),
            Err(errno) => -(errno.0 as i64),
        },
        Err(errno) => -(errno.0 as i64),
    };
    if opened < 0 {
        return opened;
    }
    let Some(target) = target.filter(|target| target.0 != opened as i32) else {
        return opened;
    };
    let caller = Caller::new(task, memory).with_process_fork_allowed(false);
    let moved = Syscall::Dup3 {
        oldfd: Fd(opened as i32),
        newfd: target,
        flags: flags & OpenFlags::O_CLOEXEC,
    };
    let result = dispatch_raw(SyscallEntry(Dispatch).call(&caller, moved, kernel).await);
    let close = Syscall::Close {
        fd: Fd(opened as i32),
    };
    let _ = SyscallEntry(Dispatch).call(&caller, close, kernel).await;
    result
}

/// What [`identify`] found for a descriptor slot, kept as the slot's WLK attachment. WLK
/// drops a slot's attachment when the slot is closed or replaced, so the answer is never
/// stale; a `dup` makes a new slot, which is looked at once more.
#[derive(Clone, Copy, Debug)]
enum Seen {
    Host(u64),
    NotHost,
}

/// The host object behind a WLK descriptor, if it is one.
pub(crate) async fn identify(
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
    fd: Fd,
) -> Option<Arc<HostObject>> {
    use wlk_syscalls::{Control, DescriptorAttachment};
    let registry = registry();
    if registry.is_empty() || fd.0 < 0 {
        return None;
    }
    registry.mount()?;
    let set = kernel.snapshot_descriptors(task, &[fd]).ok()?;
    let slot = set.get(fd)?;
    if !slot.present {
        return None;
    }
    let ours = match &slot.attachment {
        None => true,
        Some(attachment) => match attachment.downcast_ref::<Seen>() {
            Some(Seen::Host(id)) => return registry.get(*id),
            Some(Seen::NotHost) => return None,
            // Someone else's attachment: look without keeping the answer.
            None => false,
        },
    };
    let mut local = BridgeMemory::new(memory.pid(), memory.tgid() as u64, memory.aliases());
    let empty = local.map_local(vec![0; 256]).ok()?;
    let out = local.map_scratch(vec![0; 256], true).ok()?;
    // Bound to the captured slot, so the answer is about the file the attachment goes on.
    let caller = Caller::new(task, &local)
        .with_descriptors(&set)
        .with_process_fork_allowed(false);
    let statx = Syscall::Statx {
        dfd: fd,
        filename: Cstr::new(empty),
        flags: AtFlags::AT_EMPTY_PATH,
        mask: StatxMask::STATX_INO,
        buffer: StatxPtr::new(out),
    };
    SyscallEntry(Dispatch)
        .call(&caller, statx, kernel)
        .await
        .ok()?;
    let statx = <Statx as wlk_abi::GuestLayout>::read_from(&local.scratch(out))?;
    let dev = crate::hostfs::DEVICE;
    let seen = if (statx.stx_dev_major, statx.stx_dev_minor) == (dev.major, dev.minor) {
        Seen::Host(statx.stx_ino)
    } else {
        Seen::NotHost
    };
    if ours {
        // A conflict or a stale slot only means the next call looks again.
        let _ = kernel.replace_descriptor_attachment(
            task,
            &set,
            fd,
            Some(DescriptorAttachment::new(seen)),
        );
    }
    match seen {
        Seen::Host(id) => registry.get(id),
        Seen::NotHost => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_gpu_devices_buffers_and_fences_take_the_native_path() {
        let zero = std::fs::File::open("/dev/zero").unwrap();
        assert!(!is_device(zero.as_raw_fd()), "a device not allowed");
        let mut pipe = [0; 2];
        // SAFETY: pipe2, eventfd, pidfd_open and memfd_create return new descriptors owned
        // by the OwnedFds below.
        let (eventfd, pidfd, memfd) = unsafe {
            assert_eq!(libc::pipe2(pipe.as_mut_ptr(), libc::O_CLOEXEC), 0);
            (
                OwnedFd::from_raw_fd(libc::eventfd(0, libc::EFD_CLOEXEC)),
                OwnedFd::from_raw_fd(
                    libc::syscall(libc::SYS_pidfd_open, libc::getpid(), 0) as RawFd
                ),
                OwnedFd::from_raw_fd(libc::memfd_create(c"test".as_ptr(), libc::MFD_CLOEXEC)),
            )
        };
        let pipe = unsafe { [OwnedFd::from_raw_fd(pipe[0]), OwnedFd::from_raw_fd(pipe[1])] };
        for (name, fd) in [
            ("pipe", pipe[0].as_raw_fd()),
            ("eventfd", eventfd.as_raw_fd()),
            ("pidfd", pidfd.as_raw_fd()),
            ("memfd", memfd.as_raw_fd()),
        ] {
            assert!(!is_device(fd), "{name}");
        }
    }
}
