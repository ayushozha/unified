//! Native views of the caller's own memory in `/proc`.
//!
//! WLK's procfs does not know the native address space, so `maps`, `smaps`, `smaps_rollup` and
//! `auxv` of the caller's own process and threads come from the host's `/proc/<native tid>`.
//! The open returns a sealed WLK memfd holding the host file as it was at open time; glibc's
//! `pthread_getattr_np`, V8 and the JVM read such files once after opening them. `mem` is the
//! host file itself, a host object ([`crate::hostfd`]) the supervisor opens as the tracer, so
//! its reads (Chromium's ELF header and stack readers) see the live native memory.

use std::sync::{Arc, Mutex};

use wlk_abi::{Cstr, FcntlCmd, Fd, MemfdFlags, OpenFlags};
use wlk_kernel::{Dispatch, Kernel, SyscallEntry};
use wlk_syscalls::{Caller, Layer, Syscall, TaskId, UserSlice};

use crate::{AliasRegistry, BridgeMemory, platform::Request};

const PATH_MAX: usize = 4096;
const NATIVE_FILES: &[&str] = &["maps", "smaps", "smaps_rollup", "auxv", "mem"];
const F_SEAL_SEAL: u32 = 0x1;
const F_SEAL_SHRINK: u32 = 0x2;
const F_SEAL_GROW: u32 = 0x4;
const F_SEAL_WRITE: u32 = 0x8;

/// Open a native `/proc` view for `openat`/`open` of one of [`NATIVE_FILES`]; `None` leaves
/// every other path to WLK.
pub(crate) async fn open(
    request: Request,
    kernel: &Kernel,
    task: TaskId,
    mm_id: u64,
    aliases: Arc<Mutex<AliasRegistry>>,
) -> Option<i64> {
    let (path, flags) = match request.nr {
        libc::SYS_open => (request.args[0], request.args[1] as u32),
        libc::SYS_openat if request.args[0] as i32 == libc::AT_FDCWD => {
            (request.args[1], request.args[2] as u32)
        }
        _ => return None,
    };
    if OpenFlags(flags) & OpenFlags::O_ACCMODE != OpenFlags::O_RDONLY {
        return None;
    }
    let path = read_path(request.pid, path)?;
    let (process, file) = parse(&path)?;
    let memory = BridgeMemory::new(request.pid, mm_id, aliases.clone());
    if let Some(vpid) = process
        && vpid != own_vpid(kernel, task, &memory).await?
    {
        // TODO(native): other processes' native views need the virtual-to-native pid map.
        return None;
    }
    let cloexec = flags & libc::O_CLOEXEC as u32 != 0;
    if file == "mem" {
        return Some(live(kernel, task, &memory, request.pid, cloexec).await);
    }
    let bytes = match std::fs::read(format!("/proc/{}/{file}", request.pid)) {
        Ok(bytes) => bytes,
        Err(error) => return Some(-(error.raw_os_error().unwrap_or(libc::EIO) as i64)),
    };
    Some(
        snapshot(
            kernel,
            task,
            request.pid,
            mm_id,
            aliases,
            file,
            bytes,
            cloexec,
        )
        .await,
    )
}

/// `(process, file)`: `process` is `None` for `self` and `thread-self`, which are the caller.
fn parse(path: &str) -> Option<(Option<i32>, &str)> {
    let rest = path.strip_prefix("/proc/")?;
    let mut parts = rest.split('/');
    let process = match parts.next()? {
        "self" | "thread-self" => None,
        pid => Some(pid.parse().ok()?),
    };
    let mut file = parts.next()?;
    if file == "task" {
        // `/proc/<pid>/task/<tid>/<file>`: any thread of the caller shares its memory.
        parts.next()?.parse::<i32>().ok()?;
        file = parts.next()?;
    }
    (parts.next().is_none() && NATIVE_FILES.contains(&file)).then_some((process, file))
}

fn read_path(pid: libc::pid_t, address: u64) -> Option<String> {
    let mut bytes = vec![0u8; PATH_MAX];
    // A path may end near the end of its mapping; read a shorter prefix rather than fail.
    let mut len = PATH_MAX;
    while len >= 64 && !crate::read_remote(pid, address, &mut bytes[..len]) {
        len /= 2;
    }
    let end = bytes[..len].iter().position(|byte| *byte == 0)?;
    String::from_utf8(bytes[..end].to_vec()).ok()
}

async fn own_vpid(kernel: &Kernel, task: TaskId, memory: &BridgeMemory) -> Option<i32> {
    let caller = Caller::new(task, memory).with_process_fork_allowed(false);
    let pid = SyscallEntry(Dispatch)
        .call(&caller, Syscall::Getpid, kernel)
        .await
        .ok()?;
    Some(pid.to_raw() as i32)
}

/// The host's `/proc/<tid>/mem` of native thread `tid`, read-only, as a WLK descriptor.
async fn live(
    kernel: &Kernel,
    task: TaskId,
    memory: &BridgeMemory,
    tid: libc::pid_t,
    cloexec: bool,
) -> i64 {
    use std::os::fd::FromRawFd;
    let Ok(path) = std::ffi::CString::new(format!("/proc/{tid}/mem")) else {
        return -(libc::EINVAL as i64);
    };
    // SAFETY: a NUL-terminated path; the result is owned below.
    let raw = unsafe { libc::open(path.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if raw < 0 {
        return -(std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EIO) as i64);
    }
    // SAFETY: open returned a new descriptor only this supervisor owns.
    let fd = unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) };
    let flags = if cloexec {
        OpenFlags::O_CLOEXEC
    } else {
        OpenFlags(0)
    };
    crate::hostfd::materialize(
        kernel,
        task,
        memory,
        fd,
        crate::hostfd::Kind::File,
        None,
        flags,
    )
    .await
}

/// A sealed WLK memfd with `bytes`, positioned at its start.
#[allow(clippy::too_many_arguments)]
async fn snapshot(
    kernel: &Kernel,
    task: TaskId,
    pid: libc::pid_t,
    mm_id: u64,
    aliases: Arc<Mutex<AliasRegistry>>,
    file: &str,
    bytes: Vec<u8>,
    cloexec: bool,
) -> i64 {
    let mut memory = BridgeMemory::new(pid, mm_id, aliases);
    // WLK reads a memfd name up to its 250-byte limit, so the local copy covers that much.
    let mut name = format!("proc-{file}").into_bytes();
    name.resize(256, 0);
    let len = bytes.len();
    let (Ok(name), Ok(data)) = (memory.map_local(name), memory.map_local(bytes)) else {
        return -(libc::ENOMEM as i64);
    };
    let caller = Caller::new(task, &memory).with_process_fork_allowed(false);
    let mut flags = MemfdFlags::MFD_ALLOW_SEALING;
    if cloexec {
        flags |= MemfdFlags::MFD_CLOEXEC;
    }
    let call = |call| SyscallEntry(Dispatch).call(&caller, call, kernel);
    let fd = match call(Syscall::MemfdCreate {
        uname: Cstr::new(name),
        flags,
    })
    .await
    {
        Ok(fd) => Fd(fd.to_raw() as i32),
        Err(error) => return crate::signal::error_raw(&error),
    };
    let fail = |raw: i64| async move {
        let _ = call(Syscall::Close { fd }).await;
        raw
    };
    // pwrite leaves the offset at the start; a short write continues where it stopped.
    let mut written = 0;
    while written < len {
        let step = Syscall::Pwrite64 {
            fd,
            buf: UserSlice::new(data + written as u32, (len - written) as u32),
            pos: written as i64,
        };
        match call(step).await {
            Ok(count) if count.to_raw() > 0 => written += count.to_raw() as usize,
            Ok(_) => return fail(-(libc::EIO as i64)).await,
            Err(error) => return fail(crate::signal::error_raw(&error)).await,
        }
    }
    let seals = F_SEAL_SEAL | F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_WRITE;
    let seal = Syscall::Fcntl64 {
        fd,
        cmd: FcntlCmd::F_ADD_SEALS,
        arg: seals,
    };
    if let Err(error) = call(seal).await {
        return fail(crate::signal::error_raw(&error)).await;
    }
    i64::from(fd.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_native_views_of_a_process_are_taken() {
        assert_eq!(parse("/proc/self/maps"), Some((None, "maps")));
        assert_eq!(parse("/proc/thread-self/smaps"), Some((None, "smaps")));
        assert_eq!(parse("/proc/7/task/9/auxv"), Some((Some(7), "auxv")));
        assert_eq!(parse("/proc/self/mem"), Some((None, "mem")));
        assert_eq!(parse("/proc/self/status"), None);
        assert_eq!(parse("/proc/self/maps/x"), None);
        assert_eq!(parse("/proc/cpuinfo"), None);
    }
}
