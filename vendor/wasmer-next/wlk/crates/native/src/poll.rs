//! Native Linux readiness syscalls (`poll`, `select`, epoll) and the eventfd and timerfd
//! descriptors they commonly wait on, translated to WLK.
//!
//! `struct pollfd`, `fd_set` bitmaps and `struct timespec` share their x86_64 layout with WLK's
//! ABI and are mapped in place. Native `timeval`, millisecond timeouts and the pselect6
//! sigmask pack are converted through local scratch regions.

use wlk_abi::{
    ClockId, ConstEpollEventPtr, ConstKernelItimerspecPtr, ConstKernelTimespecPtr,
    ConstSigsetArgpackPtr, ConstSigsetPtr, EpollCreateFlags, EpollCtlOp, EpollEventArray,
    EventfdFlags, Fd, KernelFdSetPtr, KernelItimerspecPtr, KernelTimespecPtr, PollfdArray,
    TimerfdFlags, TimerfdSettimeFlags,
};
use wlk_syscalls::Syscall;

use crate::{BridgeMemory, newfd::Translation, platform::Request};

const POLLFD_BYTES: usize = 8;
/// Native x86_64 `struct epoll_event` is packed: `u32 events` then `u64 data`.
const NATIVE_EPOLL_EVENT: usize = 12;
/// WLK's `EpollEvent` aligns `data` to 8 bytes.
const WLK_EPOLL_EVENT: usize = 16;
/// Events copied per wait; a larger `maxevents` returns at most this many, which Linux allows.
const EPOLL_BATCH: i32 = 4096;
const EPOLL_CTL_DEL: i32 = 2;
const TIMESPEC_BYTES: usize = 16;
/// Native `struct itimerspec` matches WLK's `KernelItimerspec`.
const ITIMERSPEC_BYTES: usize = 32;
const SIGSET_MAX: usize = 128;
/// Largest select descriptor count mapped; WLK clamps `n` to its own descriptor limit.
const SELECT_MAX_FDS: u64 = 1 << 20;

pub(super) fn translate(request: Request, memory: &mut BridgeMemory) -> Option<Translation> {
    let a = request.args;
    let call = match request.nr {
        libc::SYS_poll => {
            ms_timeout(memory, a[2] as i32).and_then(|tsp| poll(memory, a[0], a[1], tsp, 0, 0))
        }
        libc::SYS_ppoll => {
            let tsp = map_or_null(memory, a[2], TIMESPEC_BYTES, true, true);
            let sigmask = map_or_null(memory, a[3], (a[4] as usize).min(SIGSET_MAX), true, false);
            tsp.zip(sigmask)
                .and_then(|(tsp, sigmask)| poll(memory, a[0], a[1], tsp, sigmask, a[4]))
        }
        libc::SYS_select => {
            let tsp = timeval_timeout(memory, request.pid, a[4]);
            tsp.and_then(|tsp| select(memory, a, tsp, 0))
        }
        libc::SYS_pselect6 => {
            let tsp = map_or_null(memory, a[4], TIMESPEC_BYTES, true, true);
            let sig = sigset_pack(memory, request.pid, a[5]);
            tsp.zip(sig)
                .and_then(|(tsp, sig)| select(memory, a, tsp, sig))
        }
        libc::SYS_epoll_create => {
            if a[0] as i32 <= 0 {
                return Some(Translation::Return(-(libc::EINVAL as i64)));
            }
            Some(Syscall::EpollCreate1 {
                flags: EpollCreateFlags(0),
            })
        }
        libc::SYS_epoll_create1 => Some(Syscall::EpollCreate1 {
            flags: EpollCreateFlags(a[0] as u32),
        }),
        libc::SYS_epoll_ctl => epoll_ctl(memory, request.pid, a),
        libc::SYS_epoll_wait => epoll_wait(memory, a, EpollTimeout::Millis(a[3] as i32), 0, 0),
        libc::SYS_epoll_pwait => {
            map_or_null(memory, a[4], (a[5] as usize).min(SIGSET_MAX), true, false).and_then(
                |sigmask| epoll_wait(memory, a, EpollTimeout::Millis(a[3] as i32), sigmask, a[5]),
            )
        }
        libc::SYS_epoll_pwait2 => {
            let timeout = map_or_null(memory, a[3], TIMESPEC_BYTES, true, false);
            let sigmask = map_or_null(memory, a[4], (a[5] as usize).min(SIGSET_MAX), true, false);
            timeout.zip(sigmask).and_then(|(timeout, sigmask)| {
                epoll_wait(memory, a, EpollTimeout::Timespec(timeout), sigmask, a[5])
            })
        }
        libc::SYS_eventfd => Some(Syscall::Eventfd2 {
            count: a[0] as u32,
            flags: EventfdFlags(0),
        }),
        libc::SYS_eventfd2 => Some(Syscall::Eventfd2 {
            count: a[0] as u32,
            flags: EventfdFlags(a[1] as u32),
        }),
        libc::SYS_timerfd_create => Some(Syscall::TimerfdCreate {
            clockid: ClockId(a[0] as i32),
            flags: TimerfdFlags(a[1] as u32),
        }),
        libc::SYS_timerfd_settime => {
            let new = map_or_null(memory, a[2], ITIMERSPEC_BYTES, true, false);
            let old = map_or_null(memory, a[3], ITIMERSPEC_BYTES, false, true);
            new.zip(old).map(|(new, old)| Syscall::TimerfdSettime64 {
                ufd: Fd(a[0] as i32),
                flags: TimerfdSettimeFlags(a[1] as u32),
                utmr: ConstKernelItimerspecPtr::new(new),
                otmr: KernelItimerspecPtr::new(old),
            })
        }
        libc::SYS_timerfd_gettime => {
            map_or_null(memory, a[1], ITIMERSPEC_BYTES, false, true).map(|old| {
                Syscall::TimerfdGettime64 {
                    ufd: Fd(a[0] as i32),
                    otmr: KernelItimerspecPtr::new(old),
                }
            })
        }
        _ => return None,
    };
    Some(match call {
        Some(call) => Translation::Call(call),
        None => Translation::Return(-(libc::EFAULT as i64)),
    })
}

fn poll(
    memory: &mut BridgeMemory,
    fds: u64,
    nfds: u64,
    tsp: u32,
    sigmask: u32,
    sigsetsize: u64,
) -> Option<Syscall> {
    let nfds = u32::try_from(nfds).unwrap_or(u32::MAX);
    let len = (nfds as usize)
        .saturating_mul(POLLFD_BYTES)
        .min(crate::MAX_TRANSFER);
    let ufds = if nfds == 0 {
        0
    } else {
        memory.map(fds, len, true, true).ok()?
    };
    Some(Syscall::PpollTime64 {
        ufds: PollfdArray::new(ufds),
        nfds,
        tsp: KernelTimespecPtr::new(tsp),
        sigmask: ConstSigsetPtr::new(sigmask),
        sigsetsize: sigsetsize.min(u64::from(u32::MAX)) as u32,
    })
}

fn select(memory: &mut BridgeMemory, a: [u64; 6], tsp: u32, sig: u32) -> Option<Syscall> {
    let n = a[0] as i32;
    let bytes = (a[0].min(SELECT_MAX_FDS) as usize).div_ceil(64) * 8;
    let mut sets = [0u32; 3];
    for (set, native) in sets.iter_mut().zip(&a[1..4]) {
        *set = map_or_null(memory, *native, bytes, true, true)?;
    }
    Some(Syscall::Pselect6Time64 {
        n,
        inp: KernelFdSetPtr::new(sets[0]),
        outp: KernelFdSetPtr::new(sets[1]),
        exp: KernelFdSetPtr::new(sets[2]),
        tsp: KernelTimespecPtr::new(tsp),
        sig: ConstSigsetArgpackPtr::new(sig),
    })
}

fn epoll_ctl(memory: &mut BridgeMemory, pid: libc::pid_t, a: [u64; 6]) -> Option<Syscall> {
    let event = if a[3] == 0 || a[1] as i32 == EPOLL_CTL_DEL {
        0
    } else {
        let mut native = [0u8; NATIVE_EPOLL_EVENT];
        if !crate::read_remote(pid, a[3], &mut native) {
            return None;
        }
        let mut wlk = vec![0u8; WLK_EPOLL_EVENT];
        wlk[0..4].copy_from_slice(&native[0..4]);
        wlk[8..16].copy_from_slice(&native[4..12]);
        memory.map_local(wlk).ok()?
    };
    Some(Syscall::EpollCtl {
        epfd: Fd(a[0] as i32),
        op: EpollCtlOp(a[1] as i32),
        fd: Fd(a[2] as i32),
        event: ConstEpollEventPtr::new(event),
    })
}

enum EpollTimeout {
    Millis(i32),
    Timespec(u32),
}

/// WLK fills a local array of 16-byte events; a fixup packs the returned ones into the native
/// 12-byte array.
fn epoll_wait(
    memory: &mut BridgeMemory,
    a: [u64; 6],
    timeout: EpollTimeout,
    sigmask: u32,
    sigsetsize: u64,
) -> Option<Syscall> {
    let requested = a[2] as i32;
    let maxevents = requested.min(EPOLL_BATCH);
    let native = a[1];
    let events = if maxevents > 0 {
        // WLK takes the events it returns (an EPOLLET or EPOLLONESHOT item stays taken), so a
        // native array the fixup cannot write must fail before the wait, not after it. Linux's
        // ep_send_events puts an event back when its copy faults.
        if !writable(
            memory.pid(),
            native,
            maxevents as usize * NATIVE_EPOLL_EVENT,
        ) {
            return None;
        }
        let addr = memory
            .map_scratch(vec![0; maxevents as usize * WLK_EPOLL_EVENT], true)
            .ok()?;
        memory.after(move |memory, raw| {
            let wlk = memory.scratch(addr);
            let packed: Vec<u8> = wlk
                .chunks_exact(WLK_EPOLL_EVENT)
                .take(raw as usize)
                .flat_map(|event| event[0..4].iter().chain(&event[8..16]).copied())
                .collect();
            if crate::write_remote(memory.pid(), native, &packed) {
                raw
            } else {
                -(libc::EFAULT as i64)
            }
        });
        addr
    } else {
        0
    };
    let epfd = Fd(a[0] as i32);
    let events = EpollEventArray::new(events);
    let sigmask = ConstSigsetPtr::new(sigmask);
    let sigsetsize = sigsetsize.min(u64::from(u32::MAX)) as u32;
    Some(match timeout {
        EpollTimeout::Millis(timeout) => Syscall::EpollPwait {
            epfd,
            events,
            maxevents,
            timeout,
            sigmask,
            sigsetsize,
        },
        EpollTimeout::Timespec(timeout) => Syscall::EpollPwait2 {
            epfd,
            events,
            maxevents,
            timeout: ConstKernelTimespecPtr::new(timeout),
            sigmask,
            sigsetsize,
        },
    })
}

/// Whether `len` bytes at `native` can be written, checked by writing back what is there.
fn writable(pid: libc::pid_t, native: u64, len: usize) -> bool {
    let mut bytes = vec![0u8; len];
    crate::read_remote(pid, native, &mut bytes) && crate::write_remote(pid, native, &bytes)
}

/// A `poll` millisecond timeout as a scratch timespec; negative means no timeout.
fn ms_timeout(memory: &mut BridgeMemory, timeout: i32) -> Option<u32> {
    if timeout < 0 {
        return Some(0);
    }
    let ms = i64::from(timeout);
    memory
        .map_scratch(timespec_bytes(ms / 1000, (ms % 1000) * 1_000_000), true)
        .ok()
}

/// A native `struct timeval` timeout as a scratch timespec. Linux `select` writes the remaining
/// time back, so a fixup converts WLK's remaining timespec to the native timeval.
fn timeval_timeout(memory: &mut BridgeMemory, pid: libc::pid_t, native: u64) -> Option<u32> {
    if native == 0 {
        return Some(0);
    }
    let mut timeval = [0u8; 16];
    if !crate::read_remote(pid, native, &mut timeval) {
        return None;
    }
    let sec = i64::from_le_bytes(timeval[0..8].try_into().ok()?);
    let usec = i64::from_le_bytes(timeval[8..16].try_into().ok()?);
    // Linux folds whole seconds out of tv_usec and rejects only negative values.
    let sec = sec.saturating_add(usec / 1_000_000);
    let nsec = if sec < 0 || usec < 0 {
        -1 // WLK rejects this timespec with EINVAL.
    } else {
        (usec % 1_000_000) * 1000
    };
    let addr = memory.map_scratch(timespec_bytes(sec, nsec), true).ok()?;
    memory.after(move |memory, raw| {
        let left = memory.scratch(addr);
        let mut timeval = [0u8; 16];
        timeval[0..8].copy_from_slice(&left[0..8]);
        let nsec = i64::from_le_bytes(left[8..16].try_into().unwrap_or_default());
        timeval[8..16].copy_from_slice(&(nsec / 1000).to_le_bytes());
        // Linux ignores a failed timeout write-back for select.
        let _ = crate::write_remote(memory.pid(), native, &timeval);
        raw
    });
    Some(addr)
}

/// The pselect6 sixth argument points at a native `{ const sigset_t *ss; size_t ss_len; }`.
fn sigset_pack(memory: &mut BridgeMemory, pid: libc::pid_t, native: u64) -> Option<u32> {
    if native == 0 {
        return Some(0);
    }
    let mut pack = [0u8; 16];
    if !crate::read_remote(pid, native, &mut pack) {
        return None;
    }
    let set = u64::from_le_bytes(pack[0..8].try_into().ok()?);
    let size = u64::from_le_bytes(pack[8..16].try_into().ok()?);
    let set = map_or_null(memory, set, (size as usize).min(SIGSET_MAX), true, false)?;
    let mut wlk = Vec::with_capacity(8);
    wlk.extend_from_slice(&set.to_le_bytes());
    wlk.extend_from_slice(&(size.min(u64::from(u32::MAX)) as u32).to_le_bytes());
    memory.map_local(wlk).ok()
}

fn timespec_bytes(sec: i64, nsec: i64) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(TIMESPEC_BYTES);
    bytes.extend_from_slice(&sec.to_le_bytes());
    bytes.extend_from_slice(&nsec.to_le_bytes());
    bytes
}

fn map_or_null(
    memory: &mut BridgeMemory,
    native: u64,
    len: usize,
    read: bool,
    write: bool,
) -> Option<u32> {
    if native == 0 {
        Some(0)
    } else {
        memory.map(native, len, read, write).ok()
    }
}
