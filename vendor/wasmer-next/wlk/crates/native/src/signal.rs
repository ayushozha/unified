//! Signals: WLK decides, Linux delivers.
//!
//! `rt_sigaction` and `rt_sigprocmask` run through WLK and then natively, so WLK's
//! dispositions and masks mirror the native ones. Signals are sent through WLK (`kill`, WLK's
//! own SIGPIPE, SIGCHLD and timers), which interrupts a WLK call the target is parked in. Each
//! [`GuestAction::Signal`] WLK hands out becomes a host signal to the native thread, whose
//! kernel runs the handler with its own masking; WLK's handler mask is undone at once. A
//! WLK-fatal signal is sent natively too, so the native task dies of it.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};

use wlk_abi::{
    ConstSigactionPtr, ConstSigsetPtr, Pid, SigactionPtr, Signal, SigprocmaskHow, SigsetPtr,
};
use wlk_kernel::{Dispatch, Kernel, SyscallEntry};
use wlk_syscalls::{Caller, Control, GuestAction, Layer, SignalFrame, SysErr, Syscall, TaskId};

use crate::{AliasRegistry, BridgeMemory, newfd::Translation, platform};

/// Linux's internal restart codes, which WLK results keep until a signal decides them.
pub(crate) const ERESTARTSYS: i64 = 512;
const ERESTARTNOINTR: i64 = 513;
const ERESTARTNOHAND: i64 = 514;
const ERESTART_RESTARTBLOCK: i64 = 516;
const SIGSET_BYTES: usize = 8;
const NATIVE_SIGACTION_BYTES: usize = 32;
/// Any trampoline makes WLK hand out handler frames; the native kernel runs the handler.
const NATIVE_TRAMPOLINE: u32 = 1;
const HANDLED: u32 = 2;

/// SIGCHLDs the supervisor sent, per native thread, so their signal stops are delivered while
/// the host's own SIGCHLD for a reaped tracee stays suppressed.
pub(crate) type Synthesized = Arc<Mutex<HashSet<libc::pid_t>>>;

/// The raw result of a WLK error: a negative errno, or a negative restart code.
pub(crate) fn error_raw(error: &SysErr) -> i64 {
    -match error {
        SysErr::Errno(errno) => errno.0 as i64,
        SysErr::Restart => ERESTARTSYS,
        SysErr::RestartNoIntr => ERESTARTNOINTR,
        SysErr::RestartNoHand => ERESTARTNOHAND,
        SysErr::RestartBlock => ERESTART_RESTARTBLOCK,
        SysErr::NamespaceBoundary => libc::ENOENT as i64,
        SysErr::NamespaceMutation => libc::EACCES as i64,
        SysErr::GuestUnwind => libc::EINTR as i64,
    }
}

/// `kill`, `tgkill` and `tkill` name guest-visible IDs, which WLK resolves.
pub(super) fn translate(request: platform::Request) -> Option<Translation> {
    let a = request.args;
    let call = match request.nr {
        libc::SYS_kill => Syscall::Kill {
            pid: a[0] as Pid,
            sig: Signal(a[1] as i32),
        },
        libc::SYS_tgkill => Syscall::Tgkill {
            tgid: a[0] as Pid,
            pid: a[1] as Pid,
            sig: Signal(a[2] as i32),
        },
        libc::SYS_tkill => Syscall::Tkill {
            pid: a[0] as Pid,
            sig: Signal(a[1] as i32),
        },
        _ => return None,
    };
    Some(Translation::Call(call))
}

pub(super) fn is_mirrored(nr: i64) -> bool {
    matches!(
        nr,
        libc::SYS_rt_sigaction | libc::SYS_rt_sigprocmask | libc::SYS_rt_sigreturn
    )
}

/// `uc_sigmask` in the kernel's x86_64 `struct ucontext`, which `rt_sigreturn` finds at the
/// stack pointer: flags, link, a 24-byte `stack_t`, then the 256-byte `struct sigcontext`.
const UC_SIGMASK: u64 = 8 + 8 + 24 + 256;

/// A native handler returns: WLK ends its handler frame with the mask the native frame
/// restores, which includes `rt_sigprocmask` changes the handler made to its saved mask.
fn sigreturn(kernel: &Kernel, task: TaskId, request: platform::Request) {
    let mut mask = [0u8; SIGSET_BYTES];
    let mask = crate::read_remote(request.pid, request.sp + UC_SIGMASK, &mut mask)
        .then(|| u64::from_le_bytes(mask));
    // An unreadable frame makes the native rt_sigreturn fail with SIGSEGV; WLK still pops.
    kernel.signal_return(task, mask);
}

/// Apply `rt_sigaction` or `rt_sigprocmask` to WLK before the native call runs. `Err` is the
/// result to return without running the native call.
pub(super) async fn mirror(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    request: platform::Request,
) -> Result<(), i64> {
    let a = request.args;
    if request.nr == libc::SYS_rt_sigreturn {
        sigreturn(kernel, task, request);
        return Ok(());
    }
    let call = if request.nr == libc::SYS_rt_sigaction {
        let act = if a[1] == 0 {
            0
        } else {
            let mut native = [0u8; NATIVE_SIGACTION_BYTES];
            if !crate::read_remote(request.pid, a[1], &mut native) {
                return Err(-(libc::EFAULT as i64));
            }
            let handler = u64::from_le_bytes(native[0..8].try_into().unwrap());
            if handler > 1 {
                register_trampoline(kernel, task, memory).await;
            }
            let mut wlk = Vec::with_capacity(16);
            wlk.extend_from_slice(&(handler.min(u64::from(HANDLED)) as u32).to_le_bytes());
            wlk.extend_from_slice(&native[8..12]); // sa_flags
            wlk.extend_from_slice(&native[24..32]); // sa_mask
            memory.map_local(wlk).map_err(|_| -(libc::EFAULT as i64))?
        };
        Syscall::RtSigaction {
            sig: Signal(a[0] as i32),
            act: ConstSigactionPtr::new(act),
            oact: SigactionPtr::new(0),
            sigsetsize: a[3] as u32,
        }
    } else {
        let set = if a[1] == 0 {
            0
        } else {
            memory
                .map(a[1], SIGSET_BYTES, true, false)
                .map_err(|_| -(libc::EFAULT as i64))?
        };
        Syscall::RtSigprocmask {
            how: SigprocmaskHow(a[0] as i32),
            nset: ConstSigsetPtr::new(set),
            oset: SigsetPtr::new(0),
            sigsetsize: a[3] as u32,
        }
    };
    let caller = Caller::new(task, memory).with_process_fork_allowed(false);
    match SyscallEntry(Dispatch).call(&caller, call, kernel).await {
        Ok(_) => Ok(()),
        Err(error) => Err(error_raw(&error)),
    }
}

/// The native runner delivers signals itself: the trampoline is a marker, with no wasm
/// function behind it for `signal-callback-register` to check.
async fn register_trampoline(kernel: &Kernel, task: TaskId, _memory: &BridgeMemory) {
    wlk_syscalls::Control::set_signal_trampoline(kernel, task, NATIVE_TRAMPOLINE);
}

/// The native thread a WLK task runs on.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NativeThread {
    pub tgid: libc::pid_t,
    pub tid: libc::pid_t,
}

/// Deliver the signal actions in `pending` natively. Returns the first handler frame, which
/// decides how an interrupted call ends.
pub(crate) fn deliver(
    thread: NativeThread,
    pending: &[GuestAction],
    exit_call: bool,
    synthesized: &Synthesized,
) -> Option<SignalFrame> {
    let mut first = None;
    for action in pending {
        match *action {
            GuestAction::Signal(frame) => {
                let signal = frame.signo();
                send(thread, signal);
                if signal == libc::SIGCHLD {
                    // Linux keeps one pending SIGCHLD however often it is sent, so one stop
                    // follows: a flag, not a count.
                    synthesized
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(thread.tid);
                }
                // WLK keeps the handler's mask, as the native kernel does, until the native
                // rt_sigreturn mirrors the mask that restores (see `sigreturn`).
                first.get_or_insert(frame);
            }
            GuestAction::Exit(status) if !exit_call && status & 0x7f != 0 => {
                // WLK took a fatal signal; the native task dies of it as well.
                send(thread, status & 0x7f);
            }
            _ => {}
        }
    }
    first
}

/// Host signals already pending natively that the supervisor raised in WLK to wake a parked
/// task: delivering WLK's copy must not send them a second time.
static RAISED_FOR_NATIVE: Mutex<Option<HashSet<(libc::pid_t, i32)>>> = Mutex::new(None);

fn raised_for_native() -> std::sync::MutexGuard<'static, Option<HashSet<(libc::pid_t, i32)>>> {
    RAISED_FOR_NATIVE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn send(thread: NativeThread, signal: i32) {
    if raised_for_native()
        .get_or_insert_with(HashSet::new)
        .remove(&(thread.tid, signal))
    {
        return;
    }
    // A standard signal sent from outside is already pending natively; sending it again from
    // another queue would run its handler twice.
    if signal < libc::SIGRTMIN()
        && native_pending(thread.tid).is_some_and(|(set, _)| set & bit(signal) != 0)
    {
        return;
    }
    // SAFETY: a plain signal syscall to a tracee thread owned by this supervisor.
    unsafe {
        libc::syscall(libc::SYS_tgkill, thread.tgid, thread.tid, signal);
    }
}

fn bit(signal: i32) -> u64 {
    1 << (signal - 1)
}

/// The signals pending natively for a thread (its own and its process's) and those it blocks,
/// from `/proc/<tid>/status`.
fn native_pending(tid: libc::pid_t) -> Option<(u64, u64)> {
    let status = std::fs::read_to_string(format!("/proc/{tid}/status")).ok()?;
    let field = |name: &str| {
        let line = status.lines().find(|line| line.starts_with(name))?;
        u64::from_str_radix(line[name.len()..].trim(), 16).ok()
    };
    Some((field("SigPnd:")? | field("ShdPnd:")?, field("SigBlk:")?))
}

/// Signals the supervisor forwards from its own signalfd: terminal signals to the root's
/// process group, requests to end or reload to the root process.
pub(crate) const FORWARDED: [i32; 7] = [
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGWINCH,
    libc::SIGTERM,
    libc::SIGHUP,
    libc::SIGUSR1,
    libc::SIGUSR2,
];

/// Block [`FORWARDED`] in the supervisor before it starts threads or tracees, and read them from
/// a non-blocking signalfd instead.
pub(crate) fn forwarded_signalfd() -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    // SAFETY: the set is initialised by sigemptyset before use, and both calls only read it.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for signal in FORWARDED {
            libc::sigaddset(&mut set, signal);
        }
        if libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) == -1 {
            return Err(std::io::Error::last_os_error());
        }
        let fd = libc::signalfd(-1, &set, libc::SFD_NONBLOCK | libc::SFD_CLOEXEC);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(std::os::fd::OwnedFd::from_raw_fd(fd))
    }
}

/// Block SIGCHLD in the supervisor and read it from a non-blocking signalfd: ptrace stops and
/// tracee exits notify the tracer with it, which wakes the supervisor loop.
pub(crate) fn child_signalfd() -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd;
    // SAFETY: the set is initialised by sigemptyset before use, and both calls only read it.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGCHLD);
        if libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut()) == -1 {
            return Err(std::io::Error::last_os_error());
        }
        let fd = libc::signalfd(-1, &set, libc::SFD_NONBLOCK | libc::SFD_CLOEXEC);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(std::os::fd::OwnedFd::from_raw_fd(fd))
    }
}

/// The signals the supervisor received since the last call.
pub(crate) fn received(fd: &std::os::fd::OwnedFd) -> Vec<i32> {
    use std::os::fd::AsRawFd;
    let mut signals = Vec::new();
    loop {
        // SAFETY: an all-integer struct the kernel fills.
        let mut info: libc::signalfd_siginfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::signalfd_siginfo>();
        // SAFETY: `info` is a writable buffer of `size` bytes.
        let read = unsafe {
            libc::read(
                fd.as_raw_fd(),
                (&mut info as *mut libc::signalfd_siginfo).cast(),
                size,
            )
        };
        if read != size as isize {
            return signals;
        }
        signals.push(info.ssi_signo as i32);
    }
}

/// The root's process group as last seen, for terminal signals once the root has exited.
static ROOT_GROUP: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// Send a signal the supervisor received to the guest. Terminal signals go to the foreground
/// process group of the WLK terminal on the root's stdin, or to the root's process group when
/// that is no WLK terminal; the others to the root process, or to every remaining process once
/// the root has exited.
pub(crate) async fn forward(
    kernel: &Kernel,
    tasks: &[(libc::pid_t, crate::scheduler::TaskRecord)],
    root: Option<(libc::pid_t, crate::scheduler::TaskRecord)>,
    aliases: Arc<Mutex<AliasRegistry>>,
    signal: i32,
) {
    let Some((native, sender)) = root.or_else(|| tasks.first().copied()) else {
        return;
    };
    let terminal = matches!(signal, libc::SIGINT | libc::SIGQUIT | libc::SIGWINCH);
    let targets: Vec<i32> = if terminal {
        if let Some((native, record)) = root {
            let group = foreground_group(kernel, record, native, aliases.clone()).await;
            ROOT_GROUP.store(group, std::sync::atomic::Ordering::Relaxed);
        }
        match ROOT_GROUP.load(std::sync::atomic::Ordering::Relaxed) {
            0 => sender_group(sender),
            group => vec![-group],
        }
    } else if let Some((_, record)) = root {
        vec![record.vpid]
    } else {
        let mut processes: Vec<i32> = tasks.iter().map(|(_, record)| record.vpid).collect();
        processes.sort_unstable();
        processes.dedup();
        processes
    };
    for pid in targets {
        let kill = Syscall::Kill {
            pid,
            sig: Signal(signal),
        };
        dispatch_as(kernel, sender, native, aliases.clone(), kill).await;
    }
}

fn sender_group(sender: crate::scheduler::TaskRecord) -> Vec<i32> {
    vec![-sender.vpid]
}

/// `TIOCGPGRP` of the root's stdin when it is a WLK terminal, else the root's process group.
async fn foreground_group(
    kernel: &Kernel,
    root: crate::scheduler::TaskRecord,
    native: libc::pid_t,
    aliases: Arc<Mutex<AliasRegistry>>,
) -> i32 {
    let mut memory = BridgeMemory::new(native, root.mm_id, aliases);
    let Ok(out) = memory.map_scratch(vec![0; 4], true) else {
        return root.vpid;
    };
    let caller = Caller::new(root.task, &memory).with_process_fork_allowed(false);
    let ioctl = Syscall::Ioctl {
        fd: wlk_abi::Fd(0),
        cmd: wlk_abi::IoctlRequest::TIOCGPGRP,
        arg: out,
    };
    if SyscallEntry(Dispatch)
        .call(&caller, ioctl, kernel)
        .await
        .is_ok()
    {
        let group = i32::from_le_bytes(memory.scratch(out)[..4].try_into().unwrap());
        if group > 0 {
            return group;
        }
    }
    match SyscallEntry(Dispatch)
        .call(&caller, Syscall::Getpgid { pid: 0 }, kernel)
        .await
    {
        Ok(group) => group.to_raw() as i32,
        Err(_) => root.vpid,
    }
}

/// Host signals pending for a task parked in a WLK call, which Linux holds while the task is
/// stopped for ptrace: each new one goes to WLK so that it interrupts the call.
pub(crate) fn parked_pending(tid: libc::pid_t) -> Vec<i32> {
    let Some((pending, blocked)) = native_pending(tid) else {
        return Vec::new();
    };
    (1..=64)
        .filter(|signal| {
            pending & !blocked & bit(*signal) != 0
                && !matches!(*signal, libc::SIGCHLD | libc::SIGKILL | libc::SIGSTOP)
        })
        .collect()
}

/// Make WLK raise `signal` for a parked task, so the WLK call it waits in is interrupted.
pub(crate) async fn wake_parked(
    kernel: &Kernel,
    record: crate::scheduler::TaskRecord,
    native: libc::pid_t,
    aliases: Arc<Mutex<AliasRegistry>>,
    signal: i32,
) {
    let kill = Syscall::Tgkill {
        tgid: record.vpid,
        pid: record.vtid,
        sig: Signal(signal),
    };
    raised_for_native()
        .get_or_insert_with(HashSet::new)
        .insert((native, signal));
    dispatch_as(kernel, record, native, aliases, kill).await;
}

/// Forget the signals raised to wake a thread's WLK call, once it completed or exited.
pub(crate) fn forget_thread(tid: libc::pid_t) {
    if let Some(raised) = raised_for_native().as_mut() {
        raised.retain(|(owner, _)| *owner != tid);
    }
}

async fn dispatch_as(
    kernel: &Kernel,
    record: crate::scheduler::TaskRecord,
    native: libc::pid_t,
    aliases: Arc<Mutex<AliasRegistry>>,
    call: Syscall,
) {
    let memory = BridgeMemory::new(native, record.mm_id, aliases);
    let caller = Caller::new(record.task, &memory).with_process_fork_allowed(false);
    let _ = SyscallEntry(Dispatch).call(&caller, call, kernel).await;
}

/// Decide a restart code from an interrupted WLK call once its signals were delivered, as
/// Linux's `handle_signal` and `do_signal` do.
pub(crate) fn resolve(
    action: platform::Action,
    frame: Option<SignalFrame>,
    request: platform::Request,
) -> platform::Action {
    let platform::Action::Return(raw) = action else {
        return action;
    };
    let code = -raw;
    if code == libc::EINTR as i64 {
        // Some WLK waits (epoll) fail with EINTR themselves; a handler still has to run under
        // the call's temporary mask.
        return match (frame, temporary_mask(request)) {
            (Some(_), Some(mask)) => {
                platform::Action::Replace(libc::SYS_rt_sigsuspend, [mask, 8, 0, 0, 0, 0])
            }
            _ => action,
        };
    }
    if !matches!(
        code,
        ERESTARTSYS | ERESTARTNOINTR | ERESTARTNOHAND | ERESTART_RESTARTBLOCK
    ) {
        return action;
    }
    let restart = match (code, frame) {
        (ERESTARTNOINTR, _) | (_, None) => true,
        (ERESTARTSYS, Some(frame)) => frame.restarts(),
        _ => false,
    };
    if frame.is_some()
        && let Some(mask) = temporary_mask(request)
    {
        // The handler must run under the call's temporary mask; the native rt_sigsuspend
        // installs it, delivers the pending signal and returns EINTR.
        return platform::Action::Replace(libc::SYS_rt_sigsuspend, [mask, 8, 0, 0, 0, 0]);
    }
    if restart {
        platform::Action::Restart
    } else {
        platform::Action::Return(-(libc::EINTR as i64))
    }
}

/// The native pointer to the signal mask a call installs while it waits.
fn temporary_mask(request: platform::Request) -> Option<u64> {
    let a = request.args;
    let mask = match request.nr {
        libc::SYS_rt_sigsuspend => a[0],
        libc::SYS_ppoll => a[3],
        libc::SYS_epoll_pwait | libc::SYS_epoll_pwait2 => a[4],
        libc::SYS_pselect6 if a[5] != 0 => {
            let mut pack = [0u8; 8];
            if !crate::read_remote(request.pid, a[5], &mut pack) {
                return None;
            }
            u64::from_le_bytes(pack)
        }
        _ => 0,
    };
    (mask != 0).then_some(mask)
}

/// `rt_sigsuspend` and `pause` wait in WLK until a signal is ready. `pause` waits with the
/// current mask, which WLK reports.
pub(super) async fn suspend_call(
    kernel: &Kernel,
    task: TaskId,
    memory: &mut BridgeMemory,
    request: platform::Request,
) -> Option<Result<Syscall, i64>> {
    let set = match request.nr {
        libc::SYS_rt_sigsuspend => match memory.map(request.args[0], SIGSET_BYTES, true, false) {
            Ok(set) => set,
            Err(_) => return Some(Err(-(libc::EFAULT as i64))),
        },
        libc::SYS_pause => {
            let current = memory.map_scratch(vec![0; SIGSET_BYTES], true).ok()?;
            let caller = Caller::new(task, memory).with_process_fork_allowed(false);
            let query = Syscall::RtSigprocmask {
                how: SigprocmaskHow::SIG_BLOCK,
                nset: ConstSigsetPtr::new(0),
                oset: SigsetPtr::new(current),
                sigsetsize: SIGSET_BYTES as u32,
            };
            if let Err(error) = SyscallEntry(Dispatch).call(&caller, query, kernel).await {
                return Some(Err(error_raw(&error)));
            }
            current
        }
        _ => return None,
    };
    Some(Ok(Syscall::RtSigsuspend {
        unewset: ConstSigsetPtr::new(set),
        sigsetsize: SIGSET_BYTES as u32,
    }))
}

/// Hand out and deliver what WLK queued for tasks running native code, which make no syscall
/// that would take it.
pub(crate) fn deliver_to_running(
    kernel: &Kernel,
    tasks: impl Iterator<Item = (TaskId, NativeThread)>,
    synthesized: &Synthesized,
) -> Vec<libc::pid_t> {
    let mut exited = Vec::new();
    for (task, thread) in tasks {
        if !kernel.work_flag(task).is_raised() {
            continue;
        }
        while let Some(action) = kernel.take_pending(task) {
            if matches!(action, GuestAction::Exit(_)) {
                exited.push(thread.tid);
            }
            if matches!(action, GuestAction::Signal(_) | GuestAction::Exit(_)) {
                deliver(thread, &[action], false, synthesized);
            }
            // TODO(native): route group stops (GuestAction::Stopped) to native job control.
        }
    }
    exited
}

/// Make WLK see a native signal death: reset the disposition the dead task had mirrored, then
/// send WLK the same signal.
pub(crate) async fn mirror_death(
    kernel: &Kernel,
    task: TaskId,
    native: libc::pid_t,
    record: crate::scheduler::TaskRecord,
    aliases: Arc<Mutex<AliasRegistry>>,
    signal: i32,
) -> bool {
    let mut memory = BridgeMemory::new(native, record.mm_id, aliases);
    let default = memory.map_local(vec![0; 16]).unwrap_or(0);
    let caller = Caller::new(task, &memory).with_process_fork_allowed(false);
    let reset = Syscall::RtSigaction {
        sig: Signal(signal),
        act: ConstSigactionPtr::new(default),
        oact: SigactionPtr::new(0),
        sigsetsize: SIGSET_BYTES as u32,
    };
    let _ = SyscallEntry(Dispatch).call(&caller, reset, kernel).await;
    let kill = Syscall::Tgkill {
        tgid: record.vpid,
        pid: record.vtid,
        sig: Signal(signal),
    };
    SyscallEntry(Dispatch)
        .call(&caller, kill, kernel)
        .await
        .is_ok()
}
