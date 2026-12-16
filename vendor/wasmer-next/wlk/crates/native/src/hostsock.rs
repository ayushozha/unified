//! Guest AF_UNIX sockets connected to host services (a Wayland compositor, D-Bus, X11).
//!
//! WLK's AF_UNIX sockets are in-kernel. When WLK finds no listener for a path or abstract name
//! that the allowlist names, the supervisor connects a host socket instead and puts it on the
//! guest's descriptor ([`crate::hostfd`]). The socket calls on it are served on the host
//! socket with the guest's buffers copied through the supervisor. A call that would block waits
//! in a WLK `ppoll` of the descriptor, so signals interrupt and restart it as they do any WLK
//! wait.

use std::{
    ffi::OsStr,
    os::{
        fd::{FromRawFd, OwnedFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::FileTypeExt,
        },
    },
    path::{Path, PathBuf},
    sync::OnceLock,
};

use wlk_abi::{
    ConstSigsetPtr, ConstSockaddrPtr, FcntlCmd, Fd, KernelTimespecPtr, OpenFlags, PollfdArray,
    Signal, Socklen,
};
use wlk_kernel::{Dispatch, Kernel, SyscallEntry};
use wlk_syscalls::{Caller, Layer, Syscall, TaskId};

use crate::{
    BridgeMemory,
    hostfd::{self, HostObject, Kind},
    platform::Request,
    volumes::Volume,
};

const SOCKADDR_UN: usize = 110;
const SOCKADDR_MAX: usize = 128;

/// Where guest paths live on the host, and which host sockets the guest may reach.
pub(crate) struct Config {
    root: PathBuf,
    volumes: Vec<Volume>,
    allow: Vec<Vec<u8>>,
    /// `O_PATH` descriptors of the root and of each volume's host directory, opened once,
    /// for [`host_dir`]'s callers to resolve guest paths beneath.
    dirs: Dirs,
}

#[derive(Default)]
struct Dirs {
    root: Option<OwnedFd>,
    volumes: Vec<Option<OwnedFd>>,
    /// The root directory's host inode, which a task at the guest's root sees as its `/`.
    root_ino: Option<u64>,
}

fn open_dir(path: &Path) -> Option<OwnedFd> {
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: a NUL-terminated path; the result is owned below.
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    // SAFETY: open returned a new descriptor only this supervisor owns.
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

impl Dirs {
    fn open(root: &Path, volumes: &[Volume]) -> Self {
        use std::os::unix::fs::MetadataExt;
        Self {
            root: open_dir(root),
            volumes: volumes
                .iter()
                .map(|volume| open_dir(&volume.host))
                .collect(),
            root_ino: std::fs::metadata(root).ok().map(|meta| meta.ino()),
        }
    }
}

static CONFIG: OnceLock<Config> = OnceLock::new();

/// The plan's default host services: Wayland, the session and system buses, X11 and PipeWire.
fn default_allowlist() -> Vec<Vec<u8>> {
    let mut allow = vec![
        b"/run/dbus/system_bus_socket".to_vec(),
        b"/tmp/.X11-unix/X*".to_vec(),
        b"@/tmp/.X11-unix/X*".to_vec(),
    ];
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        for name in ["wayland-*", "bus", "pipewire-0"] {
            let mut path = runtime.as_bytes().to_vec();
            path.push(b'/');
            path.extend_from_slice(name.as_bytes());
            allow.push(path);
        }
    }
    allow
}

pub(crate) fn configure(root: PathBuf, volumes: Vec<Volume>, extra: Vec<Vec<u8>>) {
    let mut allow = default_allowlist();
    allow.extend(extra);
    // Candidates are matched as canonical host paths, so the patterns' directories are too.
    let allow = allow.into_iter().map(canonical_pattern).collect();
    let dirs = Dirs::open(&root, &volumes);
    let _ = CONFIG.set(Config {
        root,
        volumes,
        allow,
        dirs,
    });
}

/// `pattern` is a host path or `@`-prefixed abstract name. A trailing `*` matches the rest of
/// one path component, never a `/`, so it cannot reach into other directories.
fn matches(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.strip_suffix(b"*") {
        Some(prefix) => name
            .strip_prefix(prefix)
            .is_some_and(|rest| !rest.contains(&b'/')),
        None => pattern == name,
    }
}

/// A path pattern with its directory canonicalised when that directory exists.
fn canonical_pattern(pattern: Vec<u8>) -> Vec<u8> {
    if pattern.starts_with(b"@") {
        return pattern;
    }
    let Some(slash) = pattern.iter().rposition(|byte| *byte == b'/') else {
        return pattern;
    };
    let (dir, name) = pattern.split_at(slash);
    match std::fs::canonicalize(OsStr::from_bytes(if dir.is_empty() { b"/" } else { dir })) {
        Ok(dir) => {
            let mut canonical = dir.into_os_string().into_vec();
            if canonical != b"/" {
                canonical.extend_from_slice(name);
            } else {
                canonical.extend_from_slice(&name[1..]);
            }
            canonical
        }
        Err(_) => pattern,
    }
}

impl Config {
    fn allowed(&self, name: &[u8]) -> bool {
        self.allow.iter().any(|pattern| matches(pattern, name))
    }

    /// The host path of an absolute guest path, through the volume that holds it or the root.
    fn host_path(&self, guest: &[u8]) -> Option<PathBuf> {
        let (base, rest) = self.host_location(guest)?;
        Some(base.join(OsStr::from_bytes(rest)))
    }

    /// The host directory (the root or a volume) that holds an absolute guest path, and the
    /// path below it.
    fn host_location<'a>(&self, guest: &'a [u8]) -> Option<(&Path, &'a [u8])> {
        let (volume, rest) = self.holder(guest)?;
        let base = volume.map_or(&self.root, |index| &self.volumes[index].host);
        Some((base.as_path(), rest))
    }

    /// The volume (by index; `None` for the root) that holds absolute guest path `guest`, and
    /// the path below it.
    fn holder<'a>(&self, guest: &'a [u8]) -> Option<(Option<usize>, &'a [u8])> {
        if !guest.starts_with(b"/") {
            return None;
        }
        let volume = self
            .volumes
            .iter()
            .enumerate()
            .filter(|(_, volume)| {
                guest.starts_with(&volume.guest)
                    && matches!(guest.get(volume.guest.len()), None | Some(b'/'))
            })
            .max_by_key(|(_, volume)| volume.guest.len())
            .map(|(index, _)| index);
        let rest = match volume {
            Some(index) => &guest[self.volumes[index].guest.len()..],
            None => guest,
        };
        Some((volume, rest.strip_prefix(b"/").unwrap_or(rest)))
    }
}

/// The host path of absolute guest path `guest`, through the volume that holds it or the root.
pub(crate) fn host_path(guest: &[u8]) -> Option<PathBuf> {
    CONFIG.get()?.host_path(guest)
}

/// The open host directory (the root or a volume) that holds absolute guest path `guest`, and
/// the path below it, for resolving beneath that directory.
pub(crate) fn host_dir(guest: &[u8]) -> Option<(std::os::fd::RawFd, Vec<u8>)> {
    use std::os::fd::AsRawFd;
    let config = CONFIG.get()?;
    let (volume, rest) = config.holder(guest)?;
    let dir = match volume {
        Some(index) => config.dirs.volumes.get(index)?.as_ref()?,
        None => config.dirs.root.as_ref()?,
    };
    Some((dir.as_raw_fd(), rest.to_vec()))
}

/// What WLK reports for a task's `/`: its device and inode. Mount IDs are left out: a task
/// that entered a new mount namespace (as sandboxes do) has a copy of the root mount.
type RootIdentity = (u32, u32, u64);

/// The guest root's identity, from the root task before it ran.
static GUEST_ROOT: OnceLock<RootIdentity> = OnceLock::new();

/// Record the guest root's identity from `task`, the root task, before it runs.
pub(crate) async fn record_root(kernel: &Kernel, task: TaskId) {
    let memory = BridgeMemory::new(0, 0, Default::default());
    if let Some(identity) = root_identity(kernel, task, &memory).await {
        let _ = GUEST_ROOT.set(identity);
    }
}

async fn root_identity(
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
) -> Option<RootIdentity> {
    let mut local = BridgeMemory::new(memory.pid(), memory.tgid() as u64, memory.aliases());
    let mut slash = b"/".to_vec();
    slash.resize(256, 0);
    let slash = local.map_local(slash).ok()?;
    let out = local.map_scratch(vec![0; 256], true).ok()?;
    let statx = Syscall::Statx {
        dfd: Fd(libc::AT_FDCWD),
        filename: wlk_abi::Cstr::new(slash),
        flags: wlk_abi::AtFlags(0),
        mask: wlk_abi::StatxMask::STATX_INO,
        buffer: wlk_abi::StatxPtr::new(out),
    };
    if dispatch(kernel, task, &local, statx).await != 0 {
        return None;
    }
    let statx = <wlk_abi::Statx as wlk_abi::GuestLayout>::read_from(&local.scratch(out))?;
    Some((statx.stx_dev_major, statx.stx_dev_minor, statx.stx_ino))
}

/// Whether `task`'s root is the guest's root: the host fallbacks map guest paths through the
/// root and the volumes, which a task that chrooted or pivoted would see differently. Its `/`
/// must have the guest root's device and inode, and that inode must be the root
/// directory's host inode (the root's host device is the first wlk-vfs-host folds, so its
/// numbers are the host's).
pub(crate) async fn at_global_root(kernel: &Kernel, task: TaskId, memory: &BridgeMemory) -> bool {
    let (Some(config), Some(root)) = (CONFIG.get(), GUEST_ROOT.get()) else {
        return false;
    };
    config.dirs.root_ino == Some(root.2)
        && root_identity(kernel, task, memory).await.as_ref() == Some(root)
}

/// The host socket a guest address may reach. A filesystem socket is pinned by an `O_PATH`
/// descriptor and reached through its `/proc/self/fd` link, so the inode the checks saw is the
/// one connected even if the guest swaps paths meanwhile.
struct HostTarget {
    address: Vec<u8>,
    _pin: Option<OwnedFd>,
}

fn sockaddr_un(path: &[u8]) -> Vec<u8> {
    let mut address = (libc::AF_UNIX as u16).to_ne_bytes().to_vec();
    address.extend_from_slice(path);
    address.push(0);
    address
}

/// The host target of a guest `sockaddr_un`, if the allowlist lets the guest reach it.
fn host_address(guest: &[u8]) -> Option<HostTarget> {
    let config = CONFIG.get()?;
    let path = guest.get(2..)?;
    if path.first() == Some(&0) {
        // Abstract: the name is every byte after the NUL, and is the same on the host.
        let mut name = b"@".to_vec();
        name.extend_from_slice(&path[1..]);
        return config.allowed(&name).then(|| HostTarget {
            address: guest.to_vec(),
            _pin: None,
        });
    }
    let end = path
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(path.len());
    let host = config.host_path(&path[..end])?;
    // Symlinks and `..` resolve first; the allowlist judges where the path really leads.
    let canonical = std::fs::canonicalize(&host).ok()?;
    let canonical = canonical.as_os_str().as_bytes();
    if !config.allowed(canonical) {
        return None;
    }
    let c_path = std::ffi::CString::new(canonical).ok()?;
    // SAFETY: a NUL-terminated path; the descriptor is owned below.
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: open returned a new descriptor only this supervisor owns.
    let pin = unsafe { OwnedFd::from_raw_fd(fd) };
    let link = format!("/proc/self/fd/{fd}");
    // A directory on the way may have been swapped since canonicalize: recheck the inode.
    let opened = std::fs::read_link(&link).ok()?;
    let is_socket = std::fs::metadata(&link).is_ok_and(|meta| meta.file_type().is_socket());
    if opened.as_os_str().as_bytes() != canonical || !is_socket {
        return None;
    }
    Some(HostTarget {
        address: sockaddr_un(link.as_bytes()),
        _pin: Some(pin),
    })
}

fn host_errno() -> i64 {
    -(std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO) as i64)
}

fn host(result: isize) -> i64 {
    if result >= 0 {
        result as i64
    } else {
        host_errno()
    }
}

async fn dispatch(kernel: &Kernel, task: TaskId, memory: &BridgeMemory, call: Syscall) -> i64 {
    let caller = Caller::new(task, memory).with_process_fork_allowed(false);
    match SyscallEntry(Dispatch).call(&caller, call, kernel).await {
        Ok(value) => value.to_raw(),
        Err(error) => crate::signal::error_raw(&error),
    }
}

/// `connect` of an AF_UNIX socket: WLK's first; a host service when WLK has none.
pub(crate) async fn connect(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    request: Request,
) -> Option<i64> {
    let a = request.args;
    let len = (a[2] as usize).min(SOCKADDR_UN);
    let mut address = vec![0u8; len];
    if len < 3 || !crate::read_remote(request.pid, a[1], &mut address) {
        return None;
    }
    if u16::from_ne_bytes([address[0], address[1]]) != libc::AF_UNIX as u16 {
        return None;
    }
    let fd = Fd(a[0] as i32);
    let mapped = memory.map(a[1], len, true, false).ok()?;
    let wlk = Syscall::Connect {
        fd,
        uservaddr: ConstSockaddrPtr::new(mapped),
        addrlen: len as Socklen,
    };
    let raw = dispatch(kernel, task, memory, wlk).await;
    if raw != -(libc::ECONNREFUSED as i64) && raw != -(libc::ENOENT as i64) {
        return Some(raw);
    }
    if !at_global_root(kernel, task, memory).await {
        // TODO(native): resolve a chrooted task's socket path below its own root.
        return Some(raw);
    }
    let address = absolute(kernel, task, memory, address).await;
    let Some(target) = host_address(&address) else {
        return Some(raw);
    };
    Some(
        connect_host(kernel, task, memory, fd, &target.address)
            .await
            .unwrap_or(raw),
    )
}

/// `address` with a relative socket path made absolute against the caller's WLK working
/// directory, which is where Linux resolves it; abstract and absolute addresses are unchanged.
pub(crate) async fn absolute(
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
    address: Vec<u8>,
) -> Vec<u8> {
    let path = &address[2..];
    if matches!(path.first(), None | Some(0) | Some(b'/')) {
        return address;
    }
    let end = path
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(path.len());
    let mut local = BridgeMemory::new(memory.pid(), memory.tgid() as u64, memory.aliases());
    let Ok(out) = local.map_scratch(vec![0; 4096], true) else {
        return address;
    };
    let getcwd = Syscall::Getcwd {
        buf: wlk_syscalls::UserSliceMut::new(out, 4096),
    };
    let len = dispatch(kernel, task, &local, getcwd).await;
    if len <= 0 {
        return address;
    }
    // getcwd's length counts the terminating NUL.
    let mut cwd = local.scratch(out);
    cwd.truncate(len as usize - 1);
    if cwd.last() != Some(&b'/') {
        cwd.push(b'/');
    }
    cwd.extend_from_slice(&path[..end]);
    let mut absolute = address[..2].to_vec();
    absolute.extend_from_slice(&cwd);
    absolute.push(0);
    absolute
}

/// Replace the guest's WLK socket at `fd` by a host socket connected to `address`, with the
/// same type and descriptor flags. `None` keeps WLK's result.
async fn connect_host(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    fd: Fd,
    address: &[u8],
) -> Option<i64> {
    let kind = socket_type(kernel, task, memory, fd).await?;
    let status = dispatch(
        kernel,
        task,
        memory,
        Syscall::Fcntl64 {
            fd,
            cmd: FcntlCmd::F_GETFL,
            arg: 0,
        },
    )
    .await;
    let descriptor = dispatch(
        kernel,
        task,
        memory,
        Syscall::Fcntl64 {
            fd,
            cmd: FcntlCmd::F_GETFD,
            arg: 0,
        },
    )
    .await;
    if status < 0 || descriptor < 0 {
        return None;
    }
    // SAFETY: plain socket calls; the address buffer is valid for its length.
    // Non-blocking from the start: a full listener backlog must not stall the supervisor.
    let host_fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            kind | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK,
            0,
        )
    };
    if host_fd < 0 {
        return Some(host_errno());
    }
    // SAFETY: socket returned a new descriptor that only this supervisor owns.
    let owned = unsafe { OwnedFd::from_raw_fd(host_fd) };
    let guest_nonblocking = status as u32 & OpenFlags::O_NONBLOCK.0 != 0;
    // 10 ms: a timespec of 0 s and 10,000,000 ns.
    let pause = [0i64.to_le_bytes(), 10_000_000i64.to_le_bytes()].concat();
    let pause = memory.map_local(pause).ok()?;
    loop {
        // SAFETY: the address buffer is valid for its length.
        let connected = unsafe {
            libc::connect(
                host_fd,
                address.as_ptr().cast(),
                address.len() as libc::socklen_t,
            )
        };
        if connected == 0 {
            break;
        }
        let error = host_errno();
        // A Unix socket's full backlog is EAGAIN; a blocking guest connect waits for room,
        // in a WLK sleep that a signal interrupts as it would the connect.
        if error != -(libc::EAGAIN as i64) || guest_nonblocking {
            return Some(error);
        }
        let slept = dispatch(
            kernel,
            task,
            memory,
            Syscall::ClockNanosleepTime64 {
                which_clock: wlk_abi::ClockId::CLOCK_MONOTONIC,
                flags: wlk_abi::TimerFlags(0),
                rqtp: wlk_abi::ConstKernelTimespecPtr::new(pause),
                rmtp: KernelTimespecPtr::new(0),
            },
        )
        .await;
        if slept < 0 {
            return Some(-crate::signal::ERESTARTSYS);
        }
    }
    let mut flags = OpenFlags(status as u32) & OpenFlags::O_NONBLOCK;
    if descriptor & libc::FD_CLOEXEC as i64 != 0 {
        flags |= OpenFlags::O_CLOEXEC;
    }
    let placed =
        hostfd::materialize(kernel, task, memory, owned, Kind::Socket, Some(fd), flags).await;
    Some(if placed < 0 { placed } else { 0 })
}

async fn socket_type(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    fd: Fd,
) -> Option<i32> {
    let value = memory.map_scratch(vec![0; 4], true).ok()?;
    let len = memory.map_scratch(4u32.to_le_bytes().to_vec(), true).ok()?;
    let call = Syscall::Getsockopt {
        fd,
        level: wlk_abi::SocketLevel(libc::SOL_SOCKET),
        optname: libc::SO_TYPE,
        optval: wlk_abi::Buf::new(value),
        optlen: wlk_abi::SocklenPtr::new(len),
    };
    if dispatch(kernel, task, memory, call).await < 0 {
        return None;
    }
    Some(i32::from_le_bytes(
        memory.scratch(value).get(..4)?.try_into().ok()?,
    ))
}

/// Serve a socket call on a host socket; `None` leaves the call to WLK.
pub(crate) async fn serve(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    request: Request,
    object: &HostObject,
) -> Option<i64> {
    let a = request.args;
    let fd = object.raw();
    let pid = request.pid;
    if object.kind == Kind::Stream
        && !matches!(
            request.nr,
            libc::SYS_read
                | libc::SYS_write
                | libc::SYS_readv
                | libc::SYS_writev
                | libc::SYS_fstat
                | libc::SYS_newfstatat
                | libc::SYS_statx
                | libc::SYS_ioctl
                | libc::SYS_lseek
                | libc::SYS_pread64
                | libc::SYS_pwrite64
                | libc::SYS_preadv
                | libc::SYS_pwritev
                | libc::SYS_preadv2
                | libc::SYS_pwritev2
        )
    {
        // Socket calls on a pipe fail in WLK, with ENOTSOCK for its hostfs file.
        return None;
    }
    // preadv2/pwritev2 at offset -1 use the current position, which works on streams.
    if matches!(request.nr, libc::SYS_preadv2 | libc::SYS_pwritev2) && a[3] == u64::MAX {
        let mut vector = request;
        vector.nr = if request.nr == libc::SYS_preadv2 {
            libc::SYS_readv
        } else {
            libc::SYS_writev
        };
        return Some(vectored(kernel, task, memory, vector, object).await);
    }
    Some(match request.nr {
        libc::SYS_read => receive(kernel, task, memory, request, object, a[1], a[2], 0, 0, 0).await,
        libc::SYS_recvfrom => {
            receive(
                kernel,
                task,
                memory,
                request,
                object,
                a[1],
                a[2],
                a[3] as i32,
                a[4],
                a[5],
            )
            .await
        }
        libc::SYS_write => {
            transmit(kernel, task, memory, request, object, a[1], a[2], 0, 0, 0).await
        }
        libc::SYS_sendto => {
            transmit(
                kernel,
                task,
                memory,
                request,
                object,
                a[1],
                a[2],
                a[3] as i32,
                a[4],
                a[5],
            )
            .await
        }
        libc::SYS_readv | libc::SYS_writev => vectored(kernel, task, memory, request, object).await,
        libc::SYS_sendmsg => sendmsg(kernel, task, memory, request, object).await,
        libc::SYS_recvmsg => recvmsg(kernel, task, memory, request, object).await,
        libc::SYS_sendmmsg | libc::SYS_recvmmsg => {
            multiple(kernel, task, memory, request, object).await
        }
        // SAFETY: a scalar call on a live host socket.
        libc::SYS_shutdown => host(unsafe { libc::shutdown(fd, a[1] as i32) } as isize),
        libc::SYS_getsockname | libc::SYS_getpeername => name(pid, fd, request.nr, a[1], a[2]),
        libc::SYS_getsockopt => getsockopt(pid, fd, a),
        libc::SYS_setsockopt => setsockopt(pid, fd, a),
        libc::SYS_ioctl if matches!(a[1], 0x541b | 0x5411) => {
            // FIONREAD, TIOCOUTQ: an int the host socket reports.
            let mut value: libc::c_int = 0;
            let raw = host(unsafe { libc::ioctl(fd, a[1] as _, &mut value) } as isize);
            if raw == 0 && !crate::write_remote(pid, a[2], &value.to_ne_bytes()) {
                return Some(-(libc::EFAULT as i64));
            }
            raw
        }
        libc::SYS_fstat | libc::SYS_statx | libc::SYS_newfstatat => return stat(request, fd),
        // Pipes and sockets have no position.
        libc::SYS_lseek
        | libc::SYS_pread64
        | libc::SYS_pwrite64
        | libc::SYS_preadv
        | libc::SYS_pwritev
        | libc::SYS_preadv2
        | libc::SYS_pwritev2 => -(libc::ESPIPE as i64),
        // A host socket is connected once, to an address the allowlist checked; the guest
        // names no other host destination, for connect or as a send's address.
        libc::SYS_connect => -(libc::EISCONN as i64),
        _ => return None,
    })
}

/// `fstat`, and `statx` or `newfstatat` with an empty path, of host descriptor `fd`, from the
/// host file; `None` for other calls.
pub(crate) fn stat(request: Request, fd: i32) -> Option<i64> {
    let (a, pid) = (request.args, request.pid);
    Some(match request.nr {
        libc::SYS_fstat => fstat(pid, fd, a[1]),
        libc::SYS_statx if empty_path(pid, a[1]) && a[2] as i32 & libc::AT_EMPTY_PATH != 0 => {
            statx(pid, fd, a[3] as u32, a[4])
        }
        libc::SYS_newfstatat if empty_path(pid, a[1]) && a[3] as i32 & libc::AT_EMPTY_PATH != 0 => {
            fstat(pid, fd, a[2])
        }
        _ => return None,
    })
}

fn empty_path(pid: libc::pid_t, path: u64) -> bool {
    let mut byte = [1u8];
    path != 0 && crate::read_remote(pid, path, &mut byte) && byte[0] == 0
}

/// Whether the guest's descriptor is non-blocking (`O_NONBLOCK` on its WLK file).
async fn nonblocking(kernel: &Kernel, task: TaskId, memory: &BridgeMemory, fd: Fd) -> bool {
    let status = dispatch(
        kernel,
        task,
        memory,
        Syscall::Fcntl64 {
            fd,
            cmd: FcntlCmd::F_GETFL,
            arg: 0,
        },
    )
    .await;
    status >= 0 && status as u32 & OpenFlags::O_NONBLOCK.0 != 0
}

/// Wait in WLK until the descriptor reports `events`. `Err` is how the wait ended otherwise:
/// a signal's restart code, which the socket call reports as Linux's `ERESTARTSYS`.
pub(crate) async fn wait_ready(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    fd: Fd,
    events: i16,
) -> Result<(), i64> {
    let mut pollfd = fd.0.to_le_bytes().to_vec();
    pollfd.extend_from_slice(&events.to_le_bytes());
    pollfd.extend_from_slice(&0i16.to_le_bytes());
    let ufds = memory
        .map_scratch(pollfd, true)
        .map_err(|_| -(libc::ENOMEM as i64))?;
    let call = Syscall::PpollTime64 {
        ufds: PollfdArray::new(ufds),
        nfds: 1,
        tsp: KernelTimespecPtr::new(0),
        sigmask: ConstSigsetPtr::new(0),
        sigsetsize: 0,
    };
    match dispatch(kernel, task, memory, call).await {
        raw if raw > 0 => Ok(()),
        raw if (-516..=-512).contains(&raw) => Err(-crate::signal::ERESTARTSYS),
        raw => Err(raw),
    }
}

/// Raise SIGPIPE for a stream write to a closed peer, which the host send with
/// `MSG_NOSIGNAL` did not.
async fn raise_sigpipe(kernel: &Kernel, task: TaskId, memory: &BridgeMemory) {
    let tid = dispatch(kernel, task, memory, Syscall::Gettid).await;
    let kill = Syscall::Tkill {
        pid: tid as i32,
        sig: Signal(libc::SIGPIPE),
    };
    dispatch(kernel, task, memory, kill).await;
}

#[allow(clippy::too_many_arguments)]
async fn receive(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    request: Request,
    object: &HostObject,
    buf: u64,
    len: u64,
    flags: i32,
    address: u64,
    address_len: u64,
) -> i64 {
    let len = crate::bounded_len(len);
    let mut data = vec![0u8; len];
    let mut name = [0u8; SOCKADDR_MAX];
    let mut name_len = if address == 0 {
        0
    } else {
        let mut bytes = [0u8; 4];
        if !crate::read_remote(request.pid, address_len, &mut bytes) {
            return -(libc::EFAULT as i64);
        }
        u32::from_ne_bytes(bytes).min(SOCKADDR_MAX as u32)
    };
    let fd = Fd(request.args[0] as i32);
    let got = loop {
        let raw = if object.kind == Kind::Stream {
            stream_read(object, &mut data)
        } else {
            // SAFETY: the buffers are valid for their lengths.
            host(unsafe {
                libc::recvfrom(
                    object.raw(),
                    data.as_mut_ptr().cast(),
                    len,
                    flags | libc::MSG_DONTWAIT,
                    if address == 0 {
                        std::ptr::null_mut()
                    } else {
                        name.as_mut_ptr().cast()
                    },
                    if address == 0 {
                        std::ptr::null_mut()
                    } else {
                        &mut name_len
                    },
                )
            })
        };
        if raw != -(libc::EAGAIN as i64)
            || flags & libc::MSG_DONTWAIT != 0
            || nonblocking(kernel, task, memory, fd).await
        {
            break raw;
        }
        if let Err(raw) = wait_ready(kernel, task, memory, fd, libc::POLLIN).await {
            break raw;
        }
    };
    if got < 0 {
        return got;
    }
    let mut ok = crate::write_remote(request.pid, buf, &data[..got as usize]);
    if address != 0 && name_len > 0 {
        ok &= crate::write_remote(request.pid, address, &name[..name_len as usize]);
        ok &= crate::write_remote(request.pid, address_len, &name_len.to_ne_bytes());
    }
    if ok { got } else { -(libc::EFAULT as i64) }
}

#[allow(clippy::too_many_arguments)]
async fn transmit(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    request: Request,
    object: &HostObject,
    buf: u64,
    len: u64,
    flags: i32,
    address: u64,
    address_len: u64,
) -> i64 {
    let len = crate::bounded_len(len);
    let mut data = vec![0u8; len];
    if !crate::read_remote(request.pid, buf, &mut data) {
        return -(libc::EFAULT as i64);
    }
    if address != 0 && address_len != 0 {
        return -(libc::EISCONN as i64);
    }
    send_bytes(kernel, task, memory, request, object, &data, flags).await
}

#[allow(clippy::too_many_arguments)]
async fn send_bytes(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    request: Request,
    object: &HostObject,
    data: &[u8],
    flags: i32,
) -> i64 {
    let fd = Fd(request.args[0] as i32);
    // A blocking write moves everything unless a signal or an error ends it early.
    let mut blocking = None;
    let mut sent = 0;
    loop {
        let raw = if object.kind == Kind::Stream {
            stream_write(object, &data[sent..])
        } else {
            // SAFETY: the buffer is valid for its length.
            host(unsafe {
                libc::send(
                    object.raw(),
                    data[sent..].as_ptr().cast(),
                    data.len() - sent,
                    flags | libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
                )
            })
        };
        if raw == -(libc::EPIPE as i64) && flags & libc::MSG_NOSIGNAL == 0 {
            raise_sigpipe(kernel, task, memory).await;
        }
        if raw < 0 && raw != -(libc::EAGAIN as i64) {
            return partial(sent, raw);
        }
        if raw > 0 {
            sent += raw as usize;
            if sent == data.len() {
                return sent as i64;
            }
        }
        let blocks = match blocking {
            Some(blocks) => blocks,
            None => {
                let blocks =
                    flags & libc::MSG_DONTWAIT == 0 && !nonblocking(kernel, task, memory, fd).await;
                blocking = Some(blocks);
                blocks
            }
        };
        if !blocks {
            return partial(sent, raw);
        }
        if raw > 0 {
            continue;
        }
        if let Err(raw) = wait_ready(kernel, task, memory, fd, libc::POLLOUT).await {
            return partial(sent, raw);
        }
    }
}

/// What a write ended early returns: the bytes moved, or the error when there were none.
fn partial(sent: usize, raw: i64) -> i64 {
    if sent > 0 { sent as i64 } else { raw }
}

/// The most a stream write takes when its file could not be reopened non-blocking: with
/// `POLLOUT`, a pipe has room for at least this much, so the write does not block.
const PIPE_BUF: usize = 4096;

fn stream_read(object: &HostObject, data: &mut [u8]) -> i64 {
    if object.may_block() && !object.ready(libc::POLLIN | libc::POLLHUP) {
        return -(libc::EAGAIN as i64);
    }
    // SAFETY: the buffer is valid for its length.
    host(unsafe { libc::read(object.io_raw(), data.as_mut_ptr().cast(), data.len()) })
}

fn stream_write(object: &HostObject, data: &[u8]) -> i64 {
    let mut len = data.len();
    if object.may_block() {
        if !object.ready(libc::POLLOUT) {
            return -(libc::EAGAIN as i64);
        }
        len = len.min(PIPE_BUF);
    }
    // SAFETY: the buffer is valid for `len` bytes.
    host(unsafe { libc::write(object.io_raw(), data.as_ptr().cast(), len) })
}

/// `readv`/`writev`: the guest's iovecs gathered into, or scattered from, one buffer.
async fn vectored(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    request: Request,
    object: &HostObject,
) -> i64 {
    let a = request.args;
    if a[2] > 1024 {
        return -(libc::EINVAL as i64);
    }
    let mut table = vec![0u8; a[2] as usize * 16];
    if !crate::read_remote(request.pid, a[1], &mut table) {
        return -(libc::EFAULT as i64);
    }
    let iovecs: Vec<(u64, usize)> = table
        .chunks_exact(16)
        .map(|entry| {
            (
                u64::from_le_bytes(entry[0..8].try_into().unwrap()),
                crate::bounded_len(u64::from_le_bytes(entry[8..16].try_into().unwrap())),
            )
        })
        .collect();
    let total: usize = iovecs
        .iter()
        .map(|(_, len)| len)
        .sum::<usize>()
        .min(crate::MAX_TRANSFER);
    if request.nr == libc::SYS_writev {
        let mut data = Vec::with_capacity(total);
        for (base, len) in &iovecs {
            let start = data.len();
            data.resize(start + len, 0);
            if !crate::read_remote(request.pid, *base, &mut data[start..]) {
                return -(libc::EFAULT as i64);
            }
        }
        return send_bytes(kernel, task, memory, request, object, &data, 0).await;
    }
    // One receive into the supervisor, then scattered in iovec order.
    let mut data = vec![0u8; total];
    let fd = Fd(a[0] as i32);
    let got = loop {
        let got = if object.kind == Kind::Stream {
            stream_read(object, &mut data)
        } else {
            // SAFETY: the buffer is valid for its length.
            host(unsafe {
                libc::recv(
                    object.raw(),
                    data.as_mut_ptr().cast(),
                    total,
                    libc::MSG_DONTWAIT,
                )
            })
        };
        if got != -(libc::EAGAIN as i64) || nonblocking(kernel, task, memory, fd).await {
            break got;
        }
        if let Err(raw) = wait_ready(kernel, task, memory, fd, libc::POLLIN).await {
            break raw;
        }
    };
    if got <= 0 {
        return got;
    }
    let mut at = 0;
    for (base, len) in iovecs {
        let take = len.min(got as usize - at);
        if take == 0 {
            break;
        }
        if !crate::write_remote(request.pid, base, &data[at..at + take]) {
            return -(libc::EFAULT as i64);
        }
        at += take;
    }
    got
}

fn name(pid: libc::pid_t, fd: i32, nr: i64, address: u64, address_len: u64) -> i64 {
    let mut len_bytes = [0u8; 4];
    if !crate::read_remote(pid, address_len, &mut len_bytes) {
        return -(libc::EFAULT as i64);
    }
    let mut len = u32::from_ne_bytes(len_bytes).min(SOCKADDR_MAX as u32);
    let mut name = [0u8; SOCKADDR_MAX];
    // SAFETY: the buffer is valid for `len` bytes.
    let raw = host(unsafe {
        if nr == libc::SYS_getsockname {
            libc::getsockname(fd, name.as_mut_ptr().cast(), &mut len)
        } else {
            libc::getpeername(fd, name.as_mut_ptr().cast(), &mut len)
        }
    } as isize);
    if raw == 0
        && !(crate::write_remote(pid, address, &name[..len as usize])
            && crate::write_remote(pid, address_len, &len.to_ne_bytes()))
    {
        return -(libc::EFAULT as i64);
    }
    raw
}

fn getsockopt(pid: libc::pid_t, fd: i32, a: [u64; 6]) -> i64 {
    let mut len_bytes = [0u8; 4];
    if !crate::read_remote(pid, a[4], &mut len_bytes) {
        return -(libc::EFAULT as i64);
    }
    let mut len = u32::from_ne_bytes(len_bytes).min(4096);
    let mut value = vec![0u8; len as usize];
    // SAFETY: the buffer is valid for `len` bytes.
    let raw = host(unsafe {
        libc::getsockopt(
            fd,
            a[1] as i32,
            a[2] as i32,
            value.as_mut_ptr().cast(),
            &mut len,
        )
    } as isize);
    if raw == 0
        && !(crate::write_remote(pid, a[3], &value[..len as usize])
            && crate::write_remote(pid, a[4], &len.to_ne_bytes()))
    {
        return -(libc::EFAULT as i64);
    }
    raw
}

fn setsockopt(pid: libc::pid_t, fd: i32, a: [u64; 6]) -> i64 {
    let mut value = vec![0u8; (a[4] as usize).min(4096)];
    if !crate::read_remote(pid, a[3], &mut value) {
        return -(libc::EFAULT as i64);
    }
    // SAFETY: the buffer is valid for its length.
    host(unsafe {
        libc::setsockopt(
            fd,
            a[1] as i32,
            a[2] as i32,
            value.as_ptr().cast(),
            value.len() as libc::socklen_t,
        )
    } as isize)
}

/// `statx` of a host socket or pipe shows its own type, as `fstat` does.
fn statx(pid: libc::pid_t, fd: i32, mask: u32, out: u64) -> i64 {
    // SAFETY: statx fills the zeroed struct for a live descriptor and an empty path.
    let mut buf: libc::statx = unsafe { std::mem::zeroed() };
    let raw = host(
        unsafe { libc::statx(fd, c"".as_ptr(), libc::AT_EMPTY_PATH, mask, &mut buf) } as isize,
    );
    if raw != 0 {
        return raw;
    }
    // SAFETY: `libc::statx` is plain integers, read as its bytes.
    let bytes = unsafe {
        std::slice::from_raw_parts(
            (&buf as *const libc::statx).cast::<u8>(),
            std::mem::size_of::<libc::statx>(),
        )
    };
    if crate::write_remote(pid, out, bytes) {
        0
    } else {
        -(libc::EFAULT as i64)
    }
}

/// `fstat` of a host socket or pipe shows its own type, not the hostfs file.
fn fstat(pid: libc::pid_t, fd: i32, out: u64) -> i64 {
    // SAFETY: fstat fills the zeroed struct for a live descriptor.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    let raw = host(unsafe { libc::fstat(fd, &mut stat) } as isize);
    if raw != 0 {
        return raw;
    }
    // SAFETY: `libc::stat` is plain integers, read as its bytes.
    let bytes = unsafe {
        std::slice::from_raw_parts(
            (&stat as *const libc::stat).cast::<u8>(),
            std::mem::size_of::<libc::stat>(),
        )
    };
    if crate::write_remote(pid, out, bytes) {
        0
    } else {
        -(libc::EFAULT as i64)
    }
}

/// A native `struct msghdr` read from the tracee; host and guest share the x86_64 layout.
struct Message {
    name: u64,
    namelen: u32,
    iovecs: Vec<(u64, usize)>,
    control: u64,
    controllen: usize,
}

const MSGHDR: usize = 56;
const CMSG_HDR: usize = 16;
const CONTROL_MAX: usize = 128 * 1024;

impl Message {
    fn read(pid: libc::pid_t, address: u64) -> Result<Self, i64> {
        let mut bytes = [0u8; MSGHDR];
        if !crate::read_remote(pid, address, &mut bytes) {
            return Err(-(libc::EFAULT as i64));
        }
        let u64_at = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
        let namelen = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        let (table, count) = (u64_at(16), u64_at(24));
        if count > 1024 || (u64_at(0) != 0 && (namelen as i32) < 0) {
            return Err(-(if count > 1024 {
                libc::EMSGSIZE
            } else {
                libc::EINVAL
            }) as i64);
        }
        let mut raw = vec![0u8; count as usize * 16];
        if !crate::read_remote(pid, table, &mut raw) {
            return Err(-(libc::EFAULT as i64));
        }
        let iovecs = raw
            .chunks_exact(16)
            .map(|entry| {
                (
                    u64::from_le_bytes(entry[0..8].try_into().unwrap()),
                    crate::bounded_len(u64::from_le_bytes(entry[8..16].try_into().unwrap())),
                )
            })
            .collect();
        Ok(Self {
            name: u64_at(0),
            namelen: namelen.min(SOCKADDR_MAX as u32),
            iovecs,
            control: u64_at(32),
            controllen: (u64_at(40) as usize).min(CONTROL_MAX),
        })
    }

    fn total(&self) -> usize {
        self.iovecs
            .iter()
            .map(|(_, len)| len)
            .sum::<usize>()
            .min(crate::MAX_TRANSFER)
    }
}

/// The control messages in `control`: `(offset of the data, data length, level, type)`.
fn cmsgs(control: &[u8]) -> Vec<(usize, usize, i32, i32)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + CMSG_HDR <= control.len() {
        let len = u64::from_le_bytes(control[at..at + 8].try_into().unwrap()) as usize;
        if len < CMSG_HDR || at + len > control.len() {
            break;
        }
        let level = i32::from_le_bytes(control[at + 8..at + 12].try_into().unwrap());
        let kind = i32::from_le_bytes(control[at + 12..at + 16].try_into().unwrap());
        out.push((at + CMSG_HDR, len - CMSG_HDR, level, kind));
        at += len.next_multiple_of(8);
    }
    out
}

/// `sendmsg` on a host socket. Descriptors in `SCM_RIGHTS` must be host objects, which go as
/// their host descriptors; `SCM_CREDENTIALS` is the supervisor's, the real sender.
/// x86_64's `struct mmsghdr`: a `struct msghdr`, then the `unsigned int` byte count.
const MMSGHDR_BYTES: u64 = 64;
const MMSG_LEN_OFFSET: u64 = 56;

/// `sendmmsg` and `recvmmsg` as one `sendmsg` or `recvmsg` per entry, which carries its
/// descriptors like a single call. As on Linux, an error after the first message ends the
/// batch with the count so far, `MSG_WAITFORONE` stops waiting once one has arrived, and
/// `recvmmsg`'s timeout is checked after each message (a wait for one is not cut short) and
/// left holding the time that remained.
async fn multiple(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    request: Request,
    object: &HostObject,
) -> i64 {
    let a = request.args;
    let send = request.nr == libc::SYS_sendmmsg;
    let count = a[2].min(libc::UIO_MAXIOV as u64);
    let mut flags = a[3] as i32;
    let deadline = if !send && a[4] != 0 {
        let mut timeout = [0u8; 16];
        if !crate::read_remote(request.pid, a[4], &mut timeout) {
            return -(libc::EFAULT as i64);
        }
        let seconds = i64::from_ne_bytes(timeout[..8].try_into().unwrap());
        let nanos = i64::from_ne_bytes(timeout[8..].try_into().unwrap());
        if seconds < 0 || !(0..1_000_000_000).contains(&nanos) {
            return -(libc::EINVAL as i64);
        }
        let span = std::time::Duration::new(seconds as u64, nanos as u32);
        Some(std::time::Instant::now() + span)
    } else {
        None
    };
    let mut done = 0;
    while done < count {
        let entry = a[1] + done * MMSGHDR_BYTES;
        let mut one = request;
        one.nr = if send {
            libc::SYS_sendmsg
        } else {
            libc::SYS_recvmsg
        };
        one.args = [a[0], entry, (flags & !libc::MSG_WAITFORONE) as u64, 0, 0, 0];
        let raw = if send {
            sendmsg(kernel, task, memory, one, object).await
        } else {
            recvmsg(kernel, task, memory, one, object).await
        };
        if raw < 0 {
            return if done == 0 { raw } else { done as i64 };
        }
        if !crate::write_remote(
            request.pid,
            entry + MMSG_LEN_OFFSET,
            &(raw as u32).to_ne_bytes(),
        ) {
            return if done == 0 {
                -(libc::EFAULT as i64)
            } else {
                done as i64
            };
        }
        done += 1;
        if !send && flags & libc::MSG_WAITFORONE != 0 {
            flags |= libc::MSG_DONTWAIT;
        }
        if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
            break;
        }
    }
    if let Some(deadline) = deadline {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let mut timeout = (left.as_secs() as i64).to_ne_bytes().to_vec();
        timeout.extend_from_slice(&i64::from(left.subsec_nanos()).to_ne_bytes());
        if !crate::write_remote(request.pid, a[4], &timeout) && done == 0 {
            return -(libc::EFAULT as i64);
        }
    }
    done as i64
}

async fn sendmsg(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    request: Request,
    object: &HostObject,
) -> i64 {
    let pid = request.pid;
    let message = match Message::read(pid, request.args[1]) {
        Ok(message) => message,
        Err(errno) => return errno,
    };
    let mut data = Vec::with_capacity(message.total());
    for (base, len) in &message.iovecs {
        let start = data.len();
        let len = (*len).min(crate::MAX_TRANSFER - start);
        data.resize(start + len, 0);
        if !crate::read_remote(pid, *base, &mut data[start..]) {
            return -(libc::EFAULT as i64);
        }
    }
    if message.name != 0 && message.namelen != 0 {
        return -(libc::EISCONN as i64);
    }
    let mut control = vec![0u8; message.controllen];
    if message.control != 0 && !crate::read_remote(pid, message.control, &mut control) {
        return -(libc::EFAULT as i64);
    }
    // Keep the sent objects alive until the host has their descriptors.
    let mut sent = Vec::new();
    for (at, len, level, kind) in cmsgs(&control) {
        if level != libc::SOL_SOCKET {
            continue;
        }
        if kind == libc::SCM_RIGHTS {
            for slot in (at..at + len / 4 * 4).step_by(4) {
                let fd = Fd(i32::from_le_bytes(
                    control[slot..slot + 4].try_into().unwrap(),
                ));
                let Some(object) = hostfd::identify(kernel, task, memory, fd).await else {
                    // TODO(native): pass WLK's own descriptors (pipes, WLK sockets) to host
                    // programs, which need a host twin for each.
                    eprintln!(
                        "[wlk-native] SCM_RIGHTS of WLK descriptor {} to a host socket is unsupported",
                        fd.0
                    );
                    return -(libc::EOPNOTSUPP as i64);
                };
                control[slot..slot + 4].copy_from_slice(&object.raw().to_le_bytes());
                sent.push(object);
            }
        } else if kind == libc::SCM_CREDENTIALS && len >= 12 {
            // SAFETY: getpid, getuid and getgid have no preconditions.
            let creds = unsafe { [libc::getpid() as u32, libc::getuid(), libc::getgid()] };
            for (index, value) in creds.iter().enumerate() {
                control[at + index * 4..at + index * 4 + 4].copy_from_slice(&value.to_le_bytes());
            }
        }
    }
    let flags = request.args[2] as i32;
    let fd = Fd(request.args[0] as i32);
    loop {
        let mut iov = libc::iovec {
            iov_base: data.as_mut_ptr().cast(),
            iov_len: data.len(),
        };
        // SAFETY: zero is a valid msghdr; every pointer set below outlives the call.
        let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
        header.msg_iov = &mut iov;
        header.msg_iovlen = 1;
        if !control.is_empty() {
            header.msg_control = control.as_mut_ptr().cast();
            header.msg_controllen = control.len();
        }
        let raw = host(unsafe {
            libc::sendmsg(
                object.raw(),
                &header,
                flags | libc::MSG_DONTWAIT | libc::MSG_NOSIGNAL,
            )
        });
        if raw == -(libc::EPIPE as i64) && flags & libc::MSG_NOSIGNAL == 0 {
            raise_sigpipe(kernel, task, memory).await;
            return raw;
        }
        if raw != -(libc::EAGAIN as i64)
            || flags & libc::MSG_DONTWAIT != 0
            || nonblocking(kernel, task, memory, fd).await
        {
            drop(sent);
            return raw;
        }
        if let Err(raw) = wait_ready(kernel, task, memory, fd, libc::POLLOUT).await {
            return raw;
        }
    }
}

/// `recvmsg` on a host socket. Each received descriptor becomes a host object with a WLK
/// descriptor, which replaces the host number in the guest's `SCM_RIGHTS`.
async fn recvmsg(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    request: Request,
    object: &HostObject,
) -> i64 {
    let pid = request.pid;
    let native = request.args[1];
    let message = match Message::read(pid, native) {
        Ok(message) => message,
        Err(errno) => return errno,
    };
    let flags = request.args[2] as i32;
    let fd = Fd(request.args[0] as i32);
    let mut data = vec![0u8; message.total()];
    let mut name = vec![0u8; message.namelen as usize];
    let mut control = vec![
        0u8;
        if message.control == 0 {
            0
        } else {
            message.controllen
        }
    ];
    let header = loop {
        let mut iov = libc::iovec {
            iov_base: data.as_mut_ptr().cast(),
            iov_len: data.len(),
        };
        // SAFETY: zero is a valid msghdr; every pointer set below outlives the call.
        let mut header: libc::msghdr = unsafe { std::mem::zeroed() };
        header.msg_iov = &mut iov;
        header.msg_iovlen = 1;
        if message.name != 0 {
            header.msg_name = name.as_mut_ptr().cast();
            header.msg_namelen = name.len() as u32;
        }
        if !control.is_empty() {
            header.msg_control = control.as_mut_ptr().cast();
            header.msg_controllen = control.len();
        }
        // The supervisor's copies of received descriptors must never reach an exec.
        let host_flags =
            (flags & !libc::MSG_CMSG_CLOEXEC) | libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC;
        let raw = host(unsafe { libc::recvmsg(object.raw(), &mut header, host_flags) });
        if raw >= 0 {
            break Ok((
                raw,
                header.msg_namelen,
                header.msg_controllen,
                header.msg_flags,
            ));
        }
        if raw != -(libc::EAGAIN as i64)
            || flags & libc::MSG_DONTWAIT != 0
            || nonblocking(kernel, task, memory, fd).await
        {
            break Err(raw);
        }
        if let Err(raw) = wait_ready(kernel, task, memory, fd, libc::POLLIN).await {
            break Err(raw);
        }
    };
    let (got, namelen, controllen, out_flags) = match header {
        Ok(header) => header,
        Err(raw) => return raw,
    };
    control.truncate(controllen);
    let mut open = OpenFlags::empty();
    if flags & libc::MSG_CMSG_CLOEXEC != 0 {
        open |= OpenFlags::O_CLOEXEC;
    }
    for (at, len, level, kind) in cmsgs(&control) {
        if level != libc::SOL_SOCKET || kind != libc::SCM_RIGHTS {
            continue;
        }
        for slot in (at..at + len / 4 * 4).step_by(4) {
            let raw = i32::from_le_bytes(control[slot..slot + 4].try_into().unwrap());
            // SAFETY: recvmsg installed this descriptor for the supervisor alone.
            let owned = unsafe { OwnedFd::from_raw_fd(raw) };
            let wlk = hostfd::materialize(
                kernel,
                task,
                memory,
                owned,
                hostfd::kind_of(raw),
                None,
                open,
            )
            .await;
            let wlk = if wlk < 0 { -1 } else { wlk as i32 };
            control[slot..slot + 4].copy_from_slice(&wlk.to_le_bytes());
        }
    }
    let mut written = 0;
    let mut ok = true;
    for (base, len) in &message.iovecs {
        let take = (*len).min(got as usize - written);
        if take == 0 {
            break;
        }
        ok &= crate::write_remote(pid, *base, &data[written..written + take]);
        written += take;
    }
    if message.name != 0 {
        let shown = (namelen as usize).min(name.len());
        ok &= crate::write_remote(pid, message.name, &name[..shown]);
    }
    if message.control != 0 {
        ok &= crate::write_remote(pid, message.control, &control);
    }
    ok &= crate::write_remote(pid, native + 8, &namelen.to_le_bytes())
        && crate::write_remote(pid, native + 40, &(control.len() as u64).to_le_bytes())
        && crate::write_remote(pid, native + 48, &out_flags.to_le_bytes());
    if ok { got } else { -(libc::EFAULT as i64) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_patterns_match_prefixes_and_exact_names() {
        assert!(matches(b"/run/user/1/wayland-*", b"/run/user/1/wayland-0"));
        assert!(!matches(b"/run/user/1/wayland-*", b"/run/user/1/bus"));
        assert!(!matches(
            b"/run/user/1/wayland-*",
            b"/run/user/1/wayland-0/../../docker.sock"
        ));
        assert!(!matches(b"/tmp/.X11-unix/X*", b"/tmp/.X11-unix/X0/x"));
        assert!(matches(b"/run/user/1/bus", b"/run/user/1/bus"));
        assert!(!matches(b"/run/user/1/bus", b"/run/user/1/bus2"));
    }

    #[test]
    fn guest_paths_map_through_volumes_before_the_root() {
        let config = Config {
            root: PathBuf::from("/srv/root"),
            volumes: vec![Volume {
                host: PathBuf::from("/run/user/7"),
                guest: b"/run/user/1".to_vec(),
                read_only: false,
            }],
            allow: Vec::new(),
            dirs: Dirs::default(),
        };
        assert_eq!(
            config.host_path(b"/run/user/1/wayland-0"),
            Some(PathBuf::from("/run/user/7/wayland-0"))
        );
        assert_eq!(
            config.host_path(b"/run/user/10/x"),
            Some(PathBuf::from("/srv/root/run/user/10/x"))
        );
        assert_eq!(config.host_path(b"relative"), None);
    }
}
