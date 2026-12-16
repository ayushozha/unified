//! Host devices: GPU render nodes and other allowlisted character devices, with the dma-bufs
//! and sync files they hand out.
//!
//! A DRM device's `ioctl`s take structures full of pointers into the caller's memory, nested
//! and driver-specific, so they cannot be proxied through WLK one by one. Instead:
//! - Opening an allowlisted device (by device number: DRM render nodes, and the devices named
//!   with `--host-device`) makes the supervisor open the host device and gives the guest a host
//!   object ([`crate::hostfd`]) for it.
//! - Before the guest's first `ioctl` or mapping on such a descriptor in a process, the
//!   supervisor installs (see [`crate::notify`]) a copy of the same open file in the tracee's native descriptor
//!   table at the same number as the WLK descriptor (its *twin*), and the call restarts.
//! - With a twin in place, `ioctl` and `mmap` run natively, unchanged: the kernel reads and
//!   writes the tracee's own memory, and maps the device's pages directly.
//! - Closing the WLK descriptor closes its twin too.
//!
//! Anonymous-inode host objects (dma-bufs and sync files received from a host compositor) take
//! the same path. Descriptors that device `ioctl`s create or take are converted in
//! [`fds`](crate::device::fds).

use std::{
    collections::HashMap,
    ffi::CString,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
    sync::{Mutex, OnceLock},
};

use wlk_abi::{AtFlags, Cstr, Fd, OpenFlags, Statx, StatxMask, StatxPtr};
use wlk_kernel::{Dispatch, Kernel, SyscallEntry};
use wlk_syscalls::{Caller, Control, Layer, Syscall, TaskId};

use crate::{
    BridgeMemory,
    hostfd::{self, HostObject, Kind},
    platform::{Action, Request},
};

/// DRM's character device major; render nodes are minors 128 to 255.
const DRM_MAJOR: u32 = 226;
const RENDER_MINORS: std::ops::RangeInclusive<u32> = 128..=255;

/// The host devices a guest may open: DRM render nodes, and `extra` by device number.
static ALLOWED: OnceLock<Vec<(u32, u32)>> = OnceLock::new();

/// Allow the host devices at paths `extra` (`--host-device`), besides the render nodes.
pub(crate) fn configure(extra: &[std::path::PathBuf]) -> std::io::Result<()> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let mut allowed = Vec::new();
    for path in extra {
        let metadata = std::fs::metadata(path)?;
        if !metadata.file_type().is_char_device() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("--host-device {} is not a character device", path.display()),
            ));
        }
        let rdev = metadata.rdev();
        allowed.push((libc::major(rdev), libc::minor(rdev)));
    }
    let _ = ALLOWED.set(allowed);
    Ok(())
}

/// Whether a host character device another program handed over takes the native path: any
/// DRM device (a compositor may pass a card node or a lease), or one allowed by number.
pub(crate) fn passes(major: u32, minor: u32) -> bool {
    major == DRM_MAJOR || allowed(major, minor)
}

fn allowed(major: u32, minor: u32) -> bool {
    (major == DRM_MAJOR && RENDER_MINORS.contains(&minor))
        || ALLOWED
            .get()
            .is_some_and(|allowed| allowed.contains(&(major, minor)))
}

/// Native twins: by process (native thread group) and WLK descriptor, the host object whose
/// copy the tracee holds at that number.
fn twins() -> &'static Mutex<HashMap<(libc::pid_t, i32), u64>> {
    static TWINS: OnceLock<Mutex<HashMap<(libc::pid_t, i32), u64>>> = OnceLock::new();
    TWINS.get_or_init(Mutex::default)
}

fn twin(tgid: libc::pid_t, fd: i32) -> Option<u64> {
    twins()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&(tgid, fd))
        .copied()
}

fn set_twin(tgid: libc::pid_t, fd: i32, id: Option<u64>) {
    let mut twins = twins()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match id {
        Some(id) => twins.insert((tgid, fd), id),
        None => twins.remove(&(tgid, fd)),
    };
}

/// Process `child`, just forked from `parent`, holds copies of the parent's twins at the same
/// numbers, for the same host objects as its copies of the WLK descriptors.
pub(crate) fn inherit(parent: libc::pid_t, child: libc::pid_t) {
    let mut twins = twins()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let inherited: Vec<(i32, u64)> = twins
        .iter()
        .filter(|((process, _), _)| *process == parent)
        .map(|((_, fd), id)| (*fd, *id))
        .collect();
    for (fd, id) in inherited {
        twins.insert((child, fd), id);
    }
}

/// Forget process `tgid`'s twins: it executed a new image (close-on-exec twins are gone and
/// the others are checked again) or it is gone.
pub(crate) fn forget(tgid: libc::pid_t) {
    twins()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|(process, _), _| *process != tgid);
}

/// Serve `request` for host devices: `None` leaves it to the rest of the adapter.
pub(crate) async fn handle(
    request: Request,
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
) -> Option<Action> {
    match request.nr {
        libc::SYS_open | libc::SYS_openat => open(request, kernel, task, memory)
            .await
            .map(Action::Return),
        libc::SYS_ioctl => {
            let object = hostfd::identify(kernel, task, memory, Fd(request.args[0] as i32)).await?;
            if !object.device {
                return None;
            }
            let fd = request.args[0] as i32;
            if twin(memory.tgid(), fd) != Some(object.id) {
                return Some(native(request, memory, &object, fd));
            }
            Some(
                fds::ioctl(request, kernel, task, memory, &object)
                    .await
                    .unwrap_or(Action::Native),
            )
        }
        libc::SYS_close => close(request, kernel, task, memory).await,
        libc::SYS_dup2 | libc::SYS_dup3 => replace(request, kernel, task, memory).await,
        libc::SYS_close_range => close_range(request, kernel, task, memory).await,
        _ => None,
    }
}

/// The action that runs `request` natively on host object `object`'s twin at WLK descriptor
/// `fd`: natively when the twin is in place, else after installing it, by restarting the call.
pub(crate) fn native(
    request: Request,
    memory: &BridgeMemory,
    object: &HostObject,
    fd: i32,
) -> Action {
    let tgid = memory.tgid();
    if twin(tgid, fd) == Some(object.id) {
        return Action::Native;
    }
    plant(request, memory, object, fd).map_or_else(|action| action, |()| Action::Restart)
}

/// Put host object `object`'s twin at native descriptor `fd` of `request`'s process. On
/// failure, the action that resumes the task: the call fails, or, when a signal came first,
/// it runs again (after the signal).
pub(crate) fn plant(
    request: Request,
    memory: &BridgeMemory,
    object: &HostObject,
    fd: i32,
) -> Result<(), Action> {
    use crate::notify::NotInstalled;
    // Twins are close-on-exec whatever the WLK descriptor is: an exec forgets them, and a
    // descriptor kept across it plants its twin again in the new image.
    crate::notify::install(request.pid, object.raw(), fd, true).map_err(|error| match error {
        // Back at its own syscall, which the signal's handler returns to.
        NotInstalled::Interrupted(Some(signal)) => Action::Signal(signal),
        NotInstalled::Interrupted(None) => Action::Restart,
        NotInstalled::Failed(error) => {
            Action::Return(-i64::from(error.raw_os_error().unwrap_or(libc::EIO)))
        }
    })?;
    set_twin(memory.tgid(), fd, Some(object.id));
    Ok(())
}

/// `close` of a descriptor with a twin closes the twin natively once WLK closed its own.
async fn close(
    request: Request,
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
) -> Option<Action> {
    let fd = request.args[0] as i32;
    let tgid = memory.tgid();
    twin(tgid, fd)?;
    set_twin(tgid, fd, None);
    let caller = Caller::new(task, memory).with_process_fork_allowed(false);
    let closed = SyscallEntry(Dispatch)
        .call(&caller, Syscall::Close { fd: Fd(fd) }, kernel)
        .await;
    Some(match closed {
        // The native close of the twin then returns the call's 0.
        Ok(_) => Action::Native,
        Err(error) => Action::Return(crate::signal::error_raw(&error)),
    })
}

/// `dup2`/`dup3` onto a descriptor with a twin: the twin goes once WLK replaced its descriptor,
/// as the new descriptor's file is another one (or the same one, whose twin is planted again).
async fn replace(
    request: Request,
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
) -> Option<Action> {
    let (old, new) = (request.args[0] as i32, request.args[1] as i32);
    let tgid = memory.tgid();
    twin(tgid, new)?;
    if request.nr == libc::SYS_dup2 && old == new {
        return None;
    }
    let flags = if request.nr == libc::SYS_dup3 {
        OpenFlags(request.args[2] as u32)
    } else {
        OpenFlags(0)
    };
    let caller = Caller::new(task, memory).with_process_fork_allowed(false);
    let dup = Syscall::Dup3 {
        oldfd: Fd(old),
        newfd: Fd(new),
        flags,
    };
    let raw = match SyscallEntry(Dispatch).call(&caller, dup, kernel).await {
        Ok(value) => value.to_raw(),
        Err(error) => return Some(Action::Return(crate::signal::error_raw(&error))),
    };
    set_twin(tgid, new, None);
    Some(Action::Return(
        close_natively(request, &[new]).map_or_else(|errno| -(errno as i64), |()| raw),
    ))
}

/// `close_range` over descriptors with twins closes the twins too.
async fn close_range(
    request: Request,
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
) -> Option<Action> {
    let (first, last, flags) = (
        request.args[0] as u32,
        request.args[1] as u32,
        request.args[2] as u32,
    );
    let tgid = memory.tgid();
    let covered: Vec<i32> = twins()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .keys()
        .filter(|(process, fd)| *process == tgid && (first..=last).contains(&(*fd as u32)))
        .map(|(_, fd)| *fd)
        .collect();
    if covered.is_empty() {
        return None;
    }
    let caller = Caller::new(task, memory).with_process_fork_allowed(false);
    let call = Syscall::CloseRange {
        fd: first,
        max_fd: last,
        flags: wlk_abi::CloseRangeFlags(flags),
    };
    let raw = match SyscallEntry(Dispatch).call(&caller, call, kernel).await {
        Ok(value) => value.to_raw(),
        Err(error) => return Some(Action::Return(crate::signal::error_raw(&error))),
    };
    // CLOSE_RANGE_CLOEXEC closes nothing now; the twins are close-on-exec already.
    if flags & libc::CLOSE_RANGE_CLOEXEC != 0 {
        return Some(Action::Return(raw));
    }
    for fd in &covered {
        set_twin(tgid, *fd, None);
    }
    Some(Action::Return(
        close_natively(request, &covered).map_or_else(|errno| -(errno as i64), |()| raw),
    ))
}

/// Close native descriptors `fds` of `request`'s task, consuming its stopped syscall.
fn close_natively(request: Request, fds: &[i32]) -> Result<(), i32> {
    let io = |error: std::io::Error| error.raw_os_error().unwrap_or(libc::EIO);
    let mut injection = crate::injection::Injection::begin(request.pid).map_err(io)?;
    for fd in fds {
        let _ = injection.call(libc::SYS_close, [*fd as u64, 0, 0, 0, 0, 0]);
    }
    injection.finish().map_err(io)
}

/// `open`/`openat` of an allowlisted host device: the supervisor opens the host device and the
/// guest gets a host object. `None` for anything else, which WLK opens.
async fn open(
    request: Request,
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
) -> Option<i64> {
    let (dfd, path, flags) = match request.nr {
        libc::SYS_open => (libc::AT_FDCWD, request.args[0], request.args[1] as i32),
        _ => (
            request.args[0] as i32,
            request.args[1],
            request.args[2] as i32,
        ),
    };
    let name = read_path(request.pid, path)?;
    // Devices live in /dev; other absolute paths are not looked at.
    if name.starts_with(b"/") && !name.starts_with(b"/dev/") {
        return None;
    }
    let rdev = char_device(kernel, task, memory, dfd, path, flags).await?;
    if !allowed(rdev.0, rdev.1) || !crate::hostsock::at_global_root(kernel, task, memory).await {
        return None;
    }
    if !crate::notify::available() {
        return None;
    }
    // The guest path, absolute against the caller's working directory, on the host.
    // TODO(native): resolve a device path relative to a directory descriptor.
    if dfd != libc::AT_FDCWD && !name.starts_with(b"/") {
        return None;
    }
    let mut address = vec![0, 0];
    address.extend_from_slice(&name);
    let absolute = crate::hostsock::absolute(kernel, task, memory, address).await;
    let end = absolute[2..]
        .iter()
        .position(|byte| *byte == 0)
        .map_or(absolute.len(), |end| end + 2);
    let host = crate::hostsock::host_path(&absolute[2..end])?;
    let host = CString::new(host.as_os_str().as_bytes()).ok()?;
    let host_flags =
        (flags & (libc::O_ACCMODE | libc::O_NONBLOCK)) | libc::O_CLOEXEC | libc::O_NOCTTY;
    // SAFETY: a NUL-terminated path; the result is owned below.
    let raw = unsafe { libc::open(host.as_ptr(), host_flags) };
    if raw < 0 {
        return Some(
            -(std::io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(libc::EIO) as i64),
        );
    }
    // SAFETY: open returned a new descriptor only this supervisor owns.
    let device = unsafe { OwnedFd::from_raw_fd(raw) };
    // The host path must still be the device WLK saw, and an allowed one.
    // SAFETY: fstat fills the zeroed struct for a live descriptor.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(device.as_raw_fd(), &mut stat) } != 0
        || stat.st_mode & libc::S_IFMT != libc::S_IFCHR
        || (libc::major(stat.st_rdev), libc::minor(stat.st_rdev)) != rdev
    {
        return Some(-(libc::ENXIO as i64));
    }
    let mut install = OpenFlags(0);
    if flags & libc::O_CLOEXEC != 0 {
        install |= OpenFlags::O_CLOEXEC;
    }
    if flags & libc::O_NONBLOCK != 0 {
        install |= OpenFlags::O_NONBLOCK;
    }
    Some(hostfd::materialize(kernel, task, memory, device, Kind::Stream, None, install).await)
}

/// The device number of the character device `(dfd, path)` names, as WLK resolves it.
async fn char_device(
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
    dfd: i32,
    path: u64,
    flags: i32,
) -> Option<(u32, u32)> {
    let mut local = BridgeMemory::new(memory.pid(), memory.tgid() as u64, memory.aliases());
    let filename = local.map(path, 4096, true, false).ok()?;
    let out = local.map_scratch(vec![0; 256], true).ok()?;
    let follow = if flags & libc::O_NOFOLLOW != 0 {
        AtFlags::AT_SYMLINK_NOFOLLOW
    } else {
        AtFlags(0)
    };
    let caller = Caller::new(task, &local).with_process_fork_allowed(false);
    let statx = Syscall::Statx {
        dfd: Fd(dfd),
        filename: Cstr::new(filename),
        flags: follow,
        mask: StatxMask::STATX_TYPE,
        buffer: StatxPtr::new(out),
    };
    SyscallEntry(Dispatch)
        .call(&caller, statx, kernel)
        .await
        .ok()?;
    let statx = <Statx as wlk_abi::GuestLayout>::read_from(&local.scratch(out))?;
    (u32::from(statx.stx_mode) & libc::S_IFMT == libc::S_IFCHR)
        .then_some((statx.stx_rdev_major, statx.stx_rdev_minor))
}

fn read_path(pid: libc::pid_t, address: u64) -> Option<Vec<u8>> {
    let mut bytes = vec![0u8; 4096];
    let mut len = bytes.len();
    while len >= 64 && !crate::read_remote(pid, address, &mut bytes[..len]) {
        len /= 2;
    }
    let end = bytes[..len].iter().position(|byte| *byte == 0)?;
    bytes.truncate(end);
    Some(bytes)
}

/// Descriptors that device `ioctl`s create or take, which are WLK descriptor numbers to the
/// guest and native ones to the host kernel.
pub(crate) mod fds {
    use super::*;

    /// Where an `ioctl`'s argument structure holds a descriptor.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Field {
        /// The guest names a descriptor the call takes.
        In(u64),
        /// The call writes a descriptor it created.
        Out(u64),
    }

    const IOC_TYPE_SHIFT: u64 = 8;
    const IOC_DIR_SHIFT: u64 = 30;

    /// The descriptor fields of `ioctl` `request`, by `_IOC` type and number (the structures'
    /// sizes grew over kernel versions, so the size is not compared).
    pub(crate) fn fields(request: u64) -> &'static [Field] {
        let kind = (request >> IOC_TYPE_SHIFT) & 0xff;
        let nr = request & 0xff;
        let dir = (request >> IOC_DIR_SHIFT) & 0x3;
        if dir == 0 {
            return &[];
        }
        match (kind as u8, nr) {
            // DRM_IOCTL_SYNCOBJ_EVENTFD: struct drm_syncobj_eventfd { u32 handle; u32 flags;
            // u64 point; s32 fd; u32 pad; }. A WLK eventfd has no host file, so it fails EBADF.
            (b'd', 0xcf) => &[Field::In(16)],
            // DRM_IOCTL_MODE_CREATE_LEASE: struct drm_mode_create_lease { u64 object_ids;
            // u32 object_count; u32 flags; u32 lessee_id; u32 fd; } (card nodes only).
            (b'd', 0xc6) => &[Field::Out(20)],
            // DRM_IOCTL_PRIME_HANDLE_TO_FD and _FD_TO_HANDLE: struct drm_prime_handle
            // { u32 handle; u32 flags; s32 fd; }.
            (b'd', 0x2d) => &[Field::Out(8)],
            (b'd', 0x2e) => &[Field::In(8)],
            // DRM_IOCTL_SYNCOBJ_HANDLE_TO_FD and _FD_TO_HANDLE: struct drm_syncobj_handle
            // { u32 handle; u32 flags; s32 fd; ... }.
            (b'd', 0xc1) => &[Field::Out(8)],
            (b'd', 0xc2) => &[Field::In(8)],
            // SYNC_IOC_MERGE: struct sync_merge_data { char name[32]; s32 fd2; s32 fence; ... }.
            (b'>', 3) => &[Field::In(32), Field::Out(36)],
            // DMA_BUF_IOCTL_EXPORT_SYNC_FILE and _IMPORT_SYNC_FILE:
            // struct dma_buf_{export,import}_sync_file { u32 flags; s32 fd; }.
            (b'b', 2) => &[Field::Out(4)],
            (b'b', 3) => &[Field::In(4)],
            _ => &[],
        }
    }

    fn read_i32(pid: libc::pid_t, address: u64) -> Option<i32> {
        let mut bytes = [0u8; 4];
        crate::read_remote(pid, address, &mut bytes).then(|| i32::from_ne_bytes(bytes))
    }

    /// The DRM driver behind host device `fd` (`DRM_IOCTL_VERSION`'s name), which decides
    /// what the driver-specific `ioctl` numbers mean; `None` for anything else.
    pub(crate) fn driver(fd: std::os::fd::RawFd) -> Option<String> {
        /// By device number and inode: the driver name, or `None` for no DRM driver.
        type Drivers = Mutex<HashMap<(u64, u64), Option<String>>>;
        static DRIVERS: OnceLock<Drivers> = OnceLock::new();
        // SAFETY: fstat fills the zeroed struct for a live descriptor.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut stat) } != 0
            || stat.st_mode & libc::S_IFMT != libc::S_IFCHR
            || libc::major(stat.st_rdev) != DRM_MAJOR
        {
            return None;
        }
        let key = (stat.st_rdev, stat.st_ino);
        let mut drivers = DRIVERS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(known) = drivers.get(&key) {
            return known.clone();
        }
        // struct drm_version: three ints, then name_len, name, date_len, date, desc_len, desc.
        let mut name = [0u8; 64];
        let mut version = [0u64; 8];
        version[2] = name.len() as u64;
        version[3] = name.as_mut_ptr() as u64;
        const DRM_IOCTL_VERSION: u64 = 0xc040_6400;
        // SAFETY: DRM_IOCTL_VERSION fills the 64-byte structure and at most name_len bytes of
        // the name buffer, both live for the call.
        let ok = unsafe { libc::ioctl(fd, DRM_IOCTL_VERSION as _, version.as_mut_ptr()) } == 0;
        let driver = ok.then(|| {
            let len = (version[2] as usize).min(name.len());
            String::from_utf8_lossy(&name[..len]).into_owned()
        });
        drivers.insert(key, driver.clone());
        driver
    }

    /// The descriptor fields of driver-specific `ioctl` `request` on a device of `driver`, whose
    /// presence depends on the argument structure at `argument` in task `pid`.
    pub(crate) fn driver_fields(
        driver: Option<&str>,
        request: u64,
        pid: libc::pid_t,
        argument: u64,
    ) -> Vec<Field> {
        let kind = (request >> IOC_TYPE_SHIFT) & 0xff;
        let nr = request & 0xff;
        let write_back = (request >> IOC_DIR_SHIFT) & 0x3 == 3;
        if kind != u64::from(b'd') {
            return Vec::new();
        }
        let read_u64 = |offset: u64| {
            let mut bytes = [0u8; 8];
            crate::read_remote(pid, argument + offset, &mut bytes)
                .then(|| u64::from_ne_bytes(bytes))
        };
        match (driver, nr) {
            // DRM_IOCTL_I915_GEM_EXECBUFFER2(_WR): rsvd2 (at 56) carries the in fence in its low
            // half with I915_EXEC_FENCE_IN, and receives the out fence in its high half with
            // I915_EXEC_FENCE_OUT (the _WR form only); flags are at 40.
            (Some("i915"), 0x69) => {
                const FENCE_IN: u64 = 1 << 16;
                const FENCE_OUT: u64 = 1 << 17;
                let flags = read_u64(40).unwrap_or(0);
                let mut fields = Vec::new();
                if flags & FENCE_IN != 0 {
                    fields.push(Field::In(56));
                }
                if flags & FENCE_OUT != 0 && write_back {
                    fields.push(Field::Out(60));
                }
                fields
            }
            // DRM_IOCTL_AMDGPU_FENCE_TO_HANDLE: with what == GET_SYNC_FILE_FD (at 24), the
            // handle it writes at 0 is a sync_file descriptor.
            (Some("amdgpu"), 0x54) => {
                const GET_SYNC_FILE_FD: u64 = 2;
                match read_u64(24) {
                    Some(what) if what & 0xffff_ffff == GET_SYNC_FILE_FD => vec![Field::Out(0)],
                    _ => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    /// Serve an `ioctl` whose structure holds descriptors: `None` when it holds none.
    pub(crate) async fn ioctl(
        request: Request,
        kernel: &Kernel,
        task: TaskId,
        memory: &BridgeMemory,
        object: &HostObject,
    ) -> Option<Action> {
        let argument = request.args[2];
        if argument == 0 {
            return None;
        }
        let mut fields = fields(request.args[1]).to_vec();
        let nr = request.args[1] & 0xff;
        if (0x40..0xa0).contains(&nr) {
            let driver = driver(object.raw());
            fields.extend(driver_fields(
                driver.as_deref(),
                request.args[1],
                request.pid,
                argument,
            ));
        }
        let fields = fields.as_slice();
        if fields.is_empty() {
            return None;
        }
        let tgid = memory.tgid();
        // A descriptor the call takes must be a host object whose twin is at its number.
        for field in fields {
            let Field::In(offset) = field else { continue };
            let Some(fd) = read_i32(request.pid, argument + offset) else {
                return Some(Action::Return(-(libc::EFAULT as i64)));
            };
            let Some(object) = hostfd::identify(kernel, task, memory, Fd(fd)).await else {
                // TODO(native): WLK's own descriptors (an eventfd) have no host file to pass.
                return Some(Action::Return(-(libc::EBADF as i64)));
            };
            if twin(tgid, fd) != Some(object.id) {
                return Some(
                    plant(request, memory, &object, fd)
                        .map_or_else(|action| action, |()| Action::Restart),
                );
            }
        }
        if !fields.iter().any(|field| matches!(field, Field::Out(_))) {
            return Some(Action::Native);
        }
        // A call that creates descriptors runs injected, so that its results are converted
        // before the guest sees them. These calls do not wait.
        Some(Action::Return(
            created(request, kernel, task, memory, fields)
                .await
                .unwrap_or_else(|errno| -(errno as i64)),
        ))
    }

    async fn created(
        request: Request,
        kernel: &Kernel,
        task: TaskId,
        memory: &BridgeMemory,
        fields: &[Field],
    ) -> Result<i64, i32> {
        let io = |error: std::io::Error| error.raw_os_error().unwrap_or(libc::EIO);
        let mut injection = crate::injection::Injection::begin(request.pid).map_err(io)?;
        let result = injection.call(libc::SYS_ioctl, request.args).map_err(io);
        let mut outcome = result;
        if let Ok(0..) = result {
            for field in fields {
                let Field::Out(offset) = field else { continue };
                let address = request.args[2] + offset;
                let Some(native) = read_i32(request.pid, address) else {
                    outcome = Err(libc::EFAULT);
                    break;
                };
                if let Err(errno) = adopt(
                    request,
                    kernel,
                    task,
                    memory,
                    &mut injection,
                    native,
                    address,
                )
                .await
                {
                    outcome = Err(errno);
                    break;
                }
            }
        }
        injection.finish().map_err(io)?;
        outcome
    }

    /// Make native descriptor `native`, which an `ioctl` just created in the tracee, a host
    /// object with a WLK descriptor and the tracee's copy as its twin, at the same number;
    /// when WLK uses that number already, both move to a new one, written to `address`.
    async fn adopt(
        request: Request,
        kernel: &Kernel,
        task: TaskId,
        memory: &BridgeMemory,
        injection: &mut crate::injection::Injection,
        native: i32,
        address: u64,
    ) -> Result<(), i32> {
        let tgid = memory.tgid();
        let host = take_copy(tgid, native)?;
        let cloexec = injection
            .call(
                libc::SYS_fcntl,
                [native as u64, libc::F_GETFD as u64, 0, 0, 0, 0],
            )
            .is_ok_and(|flags| flags >= 0 && flags & i64::from(libc::FD_CLOEXEC) != 0);
        let flags = if cloexec {
            OpenFlags::O_CLOEXEC
        } else {
            OpenFlags(0)
        };
        let free = kernel
            .snapshot_descriptors(task, &[Fd(native)])
            .is_ok_and(|set| set.get(Fd(native)).is_none_or(|slot| !slot.present));
        let target = free.then_some(Fd(native));
        let installed =
            hostfd::materialize(kernel, task, memory, host, Kind::Stream, target, flags).await;
        if installed < 0 {
            let _ = injection.call(libc::SYS_close, [native as u64, 0, 0, 0, 0, 0]);
            return Err(-installed as i32);
        }
        let installed = installed as i32;
        if installed != native {
            let moved = injection
                .call(
                    libc::SYS_dup3,
                    [native as u64, installed as u64, flags.0 as u64, 0, 0, 0],
                )
                .unwrap_or(-(libc::EIO as i64));
            let _ = injection.call(libc::SYS_close, [native as u64, 0, 0, 0, 0, 0]);
            if moved < 0 {
                return Err(-moved as i32);
            }
            crate::injection::write_remote(request.pid, address, &installed.to_ne_bytes())
                .map_err(|_| libc::EFAULT)?;
        }
        if let Some(object) = hostfd::identify(kernel, task, memory, Fd(installed)).await {
            set_twin(tgid, installed, Some(object.id));
        }
        Ok(())
    }

    /// A supervisor copy of process `tgid`'s native descriptor `fd` (`pidfd_getfd`, which the
    /// tracer may do).
    pub(crate) fn take_copy(tgid: libc::pid_t, fd: i32) -> Result<OwnedFd, i32> {
        let errno = || {
            std::io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(libc::EIO)
        };
        // SAFETY: pidfd_open returns a new descriptor owned below.
        let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, tgid, 0) };
        if pidfd < 0 {
            return Err(errno());
        }
        // SAFETY: pidfd_open returned a new descriptor only this supervisor owns.
        let pidfd = unsafe { OwnedFd::from_raw_fd(pidfd as i32) };
        // SAFETY: pidfd_getfd returns a new descriptor owned below.
        let copy = unsafe { libc::syscall(libc::SYS_pidfd_getfd, pidfd.as_raw_fd(), fd, 0) };
        if copy < 0 {
            return Err(errno());
        }
        // SAFETY: pidfd_getfd returned a new descriptor only this supervisor owns.
        Ok(unsafe { OwnedFd::from_raw_fd(copy as i32) })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// `_IOC(dir, type, nr, size)` on x86_64.
        const fn ioc(dir: u64, kind: u8, nr: u64, size: u64) -> u64 {
            dir << 30 | size << 16 | (kind as u64) << 8 | nr
        }
        const READ_WRITE: u64 = 3;
        const WRITE: u64 = 1;

        #[test]
        fn descriptor_fields_of_the_buffer_and_fence_ioctls() {
            // DRM_IOCTL_PRIME_HANDLE_TO_FD is 0xc00c642d.
            assert_eq!(ioc(READ_WRITE, b'd', 0x2d, 12), 0xc00c_642d);
            assert_eq!(fields(0xc00c_642d), &[Field::Out(8)]);
            assert_eq!(fields(ioc(READ_WRITE, b'd', 0x2e, 12)), &[Field::In(8)]);
            // Both sizes drm_syncobj_handle has had.
            assert_eq!(fields(ioc(READ_WRITE, b'd', 0xc1, 16)), &[Field::Out(8)]);
            assert_eq!(fields(ioc(READ_WRITE, b'd', 0xc2, 24)), &[Field::In(8)]);
            assert_eq!(
                fields(ioc(READ_WRITE, b'>', 3, 48)),
                &[Field::In(32), Field::Out(36)]
            );
            assert_eq!(fields(ioc(READ_WRITE, b'b', 2, 8)), &[Field::Out(4)]);
            assert_eq!(fields(ioc(WRITE, b'b', 3, 8)), &[Field::In(4)]);
            assert_eq!(fields(ioc(READ_WRITE, b'd', 0xc6, 24)), &[Field::Out(20)]);
            assert_eq!(fields(ioc(READ_WRITE, b'd', 0xcf, 24)), &[Field::In(16)]);
            // Other DRM ioctls carry no descriptors; plain ioctls neither.
            assert_eq!(fields(ioc(READ_WRITE, b'd', 0x09, 8)), &[]);
            assert_eq!(fields(libc::FIONREAD), &[]);
        }

        #[test]
        fn driver_fences_depend_on_the_driver_and_the_request_flags() {
            // SAFETY: getpid has no preconditions.
            let pid = unsafe { libc::getpid() };
            // drm_i915_gem_execbuffer2 with FENCE_IN and FENCE_OUT in its flags (at 40).
            let mut execbuffer = [0u64; 8];
            execbuffer[5] = (1 << 16) | (1 << 17);
            let at = std::hint::black_box(execbuffer.as_ptr()) as u64;
            let write = ioc(READ_WRITE, b'd', 0x69, 64);
            let in_only = ioc(WRITE, b'd', 0x69, 64);
            assert_eq!(
                driver_fields(Some("i915"), write, pid, at),
                [Field::In(56), Field::Out(60)]
            );
            assert_eq!(
                driver_fields(Some("i915"), in_only, pid, at),
                [Field::In(56)]
            );
            let plain = [0u64; 8];
            let plain_at = std::hint::black_box(plain.as_ptr()) as u64;
            assert_eq!(driver_fields(Some("i915"), write, pid, plain_at), []);
            // The same number is another ioctl on another driver.
            assert_eq!(driver_fields(Some("xe"), write, pid, at), []);
            assert_eq!(driver_fields(None, write, pid, at), []);
            // drm_amdgpu_fence_to_handle asking for a sync file (what, at 24, is 2).
            let mut to_handle = [0u64; 4];
            to_handle[3] = 2;
            let at = std::hint::black_box(to_handle.as_ptr()) as u64;
            let request = ioc(READ_WRITE, b'd', 0x54, 32);
            assert_eq!(
                driver_fields(Some("amdgpu"), request, pid, at),
                [Field::Out(0)]
            );
            let fence = [0u64; 4];
            let fence_at = std::hint::black_box(fence.as_ptr()) as u64;
            assert_eq!(driver_fields(Some("amdgpu"), request, pid, fence_at), []);
        }
    }
}
