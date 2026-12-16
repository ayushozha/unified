//! The WLK host for native guests, whose monotonic clock is the host's `CLOCK_MONOTONIC`, and
//! the native clock and timer syscalls translated to WLK.
//!
//! Native guests read clocks through the vDSO without a syscall stop, so the absolute
//! deadlines they pass to WLK (futex bitset waits, `TFD_TIMER_ABSTIME`, `clock_nanosleep`)
//! are host `CLOCK_MONOTONIC` values. `TokioHost` counts from its own start instead.

use std::{
    collections::HashMap,
    io,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};

use wlk_abi::{
    ClockId, ConstKernelItimerspecPtr, ConstKernelOldItimervalPtr, ConstKernelTimespecPtr,
    ConstSigeventPtr, ItimerWhich, KernelItimerspecPtr, KernelOldItimervalPtr, KernelTimespecPtr,
    TimerFlags, TimerId, TimerIdPtr,
};
use wlk_host::{Executor, Host, LocalFuture, ThreadCpuClock, TokioHost};
use wlk_syscalls::Syscall;

use crate::{BridgeMemory, cputime, newfd::Translation, platform::Request};

const TIMESPEC_BYTES: usize = 16;
const ITIMERSPEC_BYTES: usize = 32;
/// Native `struct itimerval` is two 16-byte timevals; WLK's uses 32-bit fields.
const NATIVE_ITIMERVAL_BYTES: usize = 32;
const WLK_ITIMERVAL_BYTES: usize = 16;
const SIGEVENT_BYTES: usize = 64;
const ITIMER_REAL: i32 = 0;

pub(crate) struct NativeHost {
    inner: TokioHost,
    /// Host `CLOCK_MONOTONIC` read just before `inner` started. Rust's `Instant` uses the same
    /// clock on Linux, so `inner` time plus `origin` is host time, at most a few nanoseconds
    /// early; sleeps therefore never end before their host deadline.
    origin: Duration,
}

impl NativeHost {
    pub(crate) fn new() -> Self {
        let origin = host_monotonic();
        Self {
            inner: TokioHost::default(),
            origin,
        }
    }

    fn inner_deadline(&self, deadline: Duration) -> Duration {
        deadline.saturating_sub(self.origin)
    }
}

pub(crate) fn host_monotonic() -> Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `ts` is a valid timespec to write and the clock id is a constant.
    let ret = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    assert_eq!(ret, 0, "CLOCK_MONOTONIC is always available on Linux");
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

impl Host for NativeHost {
    fn realtime(&self) -> Duration {
        self.inner.realtime()
    }

    fn monotonic(&self) -> Duration {
        host_monotonic()
    }

    fn sleep(&self, duration: Duration) -> LocalFuture<'_, ()> {
        self.inner.sleep(duration)
    }

    fn sleep_until(&self, deadline: Duration) -> LocalFuture<'_, ()> {
        self.inner.sleep_until(self.inner_deadline(deadline))
    }

    fn sleep_until_range(&self, deadline: Duration, slack: Duration) -> LocalFuture<'_, ()> {
        self.inner
            .sleep_until_range(self.inner_deadline(deadline), slack)
    }

    fn thread_cpu_time(&self) -> Option<Duration> {
        self.inner.thread_cpu_time()
    }

    fn thread_cpu_clock(&self) -> Option<Arc<dyn ThreadCpuClock>> {
        self.inner.thread_cpu_clock()
    }

    fn random(&self, buf: &mut [u8]) {
        self.inner.random(buf);
    }

    fn executor(&self) -> &dyn Executor {
        self.inner.executor()
    }

    fn report(&self, message: &str) {
        self.inner.report(message);
    }

    fn shared_pages(&self, size: u64) -> io::Result<Arc<dyn wlk_pages::SharedPages>> {
        self.inner.shared_pages(size)
    }
}

/// Translate the native clock syscalls. `gettimeofday` and `time` have no WLK form and read
/// `CLOCK_REALTIME` into scratch; `nanosleep` is a relative `CLOCK_MONOTONIC` sleep, as on Linux.
pub(super) fn translate(request: Request, memory: &mut BridgeMemory) -> Option<Translation> {
    let a = request.args;
    if request.nr == libc::SYS_clock_gettime
        && let Some(raw) = cpu_clock(memory, a[0] as i32, a[1])
    {
        return Some(Translation::Return(raw));
    }
    if cpu_timer(request) {
        // TODO(native): WLK runs CPU-time timers on its host thread clock, the supervisor's.
        // Drive them from the tracee's accounting (cputime.rs) instead.
        return Some(Translation::Return(-(libc::EINVAL as i64)));
    }
    let call = match request.nr {
        libc::SYS_clock_gettime => {
            map_or_null(memory, a[1], true).map(|tp| Syscall::ClockGettime64 {
                which_clock: ClockId(a[0] as i32),
                tp: KernelTimespecPtr::new(tp),
            })
        }
        libc::SYS_clock_getres => {
            map_or_null(memory, a[1], true).map(|tp| Syscall::ClockGetresTime64 {
                which_clock: ClockId(a[0] as i32),
                tp: KernelTimespecPtr::new(tp),
            })
        }
        libc::SYS_clock_nanosleep => sleep(
            memory,
            request,
            ClockId(a[0] as i32),
            a[1] as u32,
            a[2],
            a[3],
        ),
        libc::SYS_nanosleep => sleep(memory, request, ClockId::CLOCK_MONOTONIC, 0, a[0], a[1]),
        libc::SYS_gettimeofday => realtime(memory, move |memory, sec, nsec| {
            let mut ok = true;
            if a[0] != 0 {
                let mut timeval = sec.to_le_bytes().to_vec();
                timeval.extend_from_slice(&(nsec / 1000).to_le_bytes());
                ok &= crate::write_remote(memory.pid(), a[0], &timeval);
            }
            if a[1] != 0 {
                // struct timezone is obsolete; Linux reports zero minutes west and no DST.
                ok &= crate::write_remote(memory.pid(), a[1], &[0; 8]);
            }
            if ok { 0 } else { -(libc::EFAULT as i64) }
        }),
        libc::SYS_time => realtime(memory, move |memory, sec, _| {
            if a[0] != 0 && !crate::write_remote(memory.pid(), a[0], &sec.to_le_bytes()) {
                return -(libc::EFAULT as i64);
            }
            sec
        }),
        libc::SYS_alarm => alarm(memory, a[0]),
        libc::SYS_setitimer => {
            let value = itimerval_in(memory, request.pid, a[1]);
            let old = itimerval_out(memory, a[2]);
            value.zip(old).map(|(value, ovalue)| Syscall::Setitimer {
                which: ItimerWhich(a[0] as i32),
                value: ConstKernelOldItimervalPtr::new(value),
                ovalue: KernelOldItimervalPtr::new(ovalue),
            })
        }
        libc::SYS_getitimer => itimerval_out(memory, a[1]).map(|value| Syscall::Getitimer {
            which: ItimerWhich(a[0] as i32),
            value: KernelOldItimervalPtr::new(value),
        }),
        libc::SYS_timer_create => {
            let event = sigevent(memory, request.pid, a[1]);
            let id = map_len(memory, a[2], 4, false, true);
            event.zip(id).map(|(event, id)| Syscall::TimerCreate {
                which_clock: ClockId(a[0] as i32),
                timer_event_spec: ConstSigeventPtr::new(event),
                created_timer_id: TimerIdPtr::new(id),
            })
        }
        libc::SYS_timer_settime => {
            let new = map_len(memory, a[2], ITIMERSPEC_BYTES, true, false);
            let old = map_len(memory, a[3], ITIMERSPEC_BYTES, false, true);
            new.zip(old).map(|(new, old)| Syscall::TimerSettime64 {
                timer_id: a[0] as TimerId,
                flags: TimerFlags(a[1] as u32),
                new_setting: ConstKernelItimerspecPtr::new(new),
                old_setting: KernelItimerspecPtr::new(old),
            })
        }
        libc::SYS_timer_gettime => {
            map_len(memory, a[1], ITIMERSPEC_BYTES, false, true).map(|setting| {
                Syscall::TimerGettime64 {
                    timer_id: a[0] as TimerId,
                    setting: KernelItimerspecPtr::new(setting),
                }
            })
        }
        libc::SYS_timer_getoverrun => Some(Syscall::TimerGetoverrun {
            timer_id: a[0] as TimerId,
        }),
        libc::SYS_timer_delete => Some(Syscall::TimerDelete {
            timer_id: a[0] as TimerId,
        }),
        _ => return None,
    };
    Some(match call {
        Some(call) => Translation::Call(call),
        None => Translation::Return(-(libc::EFAULT as i64)),
    })
}

/// `alarm` is `setitimer(ITIMER_REAL)` with whole seconds; it returns the seconds the old
/// alarm had left, rounded to nearest and at least one if any time was left, as Linux does.
fn alarm(memory: &mut BridgeMemory, seconds: u64) -> Option<Syscall> {
    let sec = seconds.min(i32::MAX as u64) as i32;
    let value = memory.map_local(wlk_itimerval([0, 0, sec, 0])).ok()?;
    let old = memory
        .map_scratch(vec![0; WLK_ITIMERVAL_BYTES], true)
        .ok()?;
    memory.after(move |memory, _| {
        let [_, _, sec, usec] = read_wlk_itimerval(&memory.scratch(old));
        i64::from(sec) + i64::from(usec >= 500_000 || (sec == 0 && usec > 0))
    });
    Some(Syscall::Setitimer {
        which: ItimerWhich(ITIMER_REAL),
        value: ConstKernelOldItimervalPtr::new(value),
        ovalue: KernelOldItimervalPtr::new(old),
    })
}

/// A native itimerval input narrowed to WLK's 32-bit fields.
fn itimerval_in(memory: &mut BridgeMemory, pid: libc::pid_t, native: u64) -> Option<u32> {
    if native == 0 {
        return Some(0);
    }
    let mut bytes = [0u8; NATIVE_ITIMERVAL_BYTES];
    if !crate::read_remote(pid, native, &mut bytes) {
        return None;
    }
    let fields: [i32; 4] = std::array::from_fn(|index| {
        let value = i64::from_le_bytes(bytes[index * 8..index * 8 + 8].try_into().unwrap());
        value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
    });
    memory.map_local(wlk_itimerval(fields)).ok()
}

/// A WLK itimerval output, widened into the native one by a fixup.
fn itimerval_out(memory: &mut BridgeMemory, native: u64) -> Option<u32> {
    if native == 0 {
        return Some(0);
    }
    let addr = memory
        .map_scratch(vec![0; WLK_ITIMERVAL_BYTES], true)
        .ok()?;
    memory.after(move |memory, raw| {
        let fields = read_wlk_itimerval(&memory.scratch(addr));
        let bytes: Vec<u8> = fields
            .iter()
            .flat_map(|field| i64::from(*field).to_le_bytes())
            .collect();
        if crate::write_remote(memory.pid(), native, &bytes) {
            raw
        } else {
            -(libc::EFAULT as i64)
        }
    });
    Some(addr)
}

fn wlk_itimerval(fields: [i32; 4]) -> Vec<u8> {
    fields
        .iter()
        .flat_map(|field| field.to_le_bytes())
        .collect()
}

fn read_wlk_itimerval(bytes: &[u8]) -> [i32; 4] {
    std::array::from_fn(|index| {
        bytes
            .get(index * 4..index * 4 + 4)
            .map_or(0, |field| i32::from_le_bytes(field.try_into().unwrap()))
    })
}

/// Native `struct sigevent` has an 8-byte `sigval` first; WLK's is 4 bytes, which shifts the
/// signal number, notification and thread ID.
fn sigevent(memory: &mut BridgeMemory, pid: libc::pid_t, native: u64) -> Option<u32> {
    if native == 0 {
        return Some(0);
    }
    let mut bytes = [0u8; SIGEVENT_BYTES];
    if !crate::read_remote(pid, native, &mut bytes) {
        return None;
    }
    let mut wlk = vec![0u8; SIGEVENT_BYTES];
    // TODO(native): WLK keeps a 32-bit sigval, and native delivery does not pass siginfo, so
    // a pointer sigval (glibc SIGEV_THREAD) does not reach the guest.
    wlk[0..4].copy_from_slice(&bytes[0..4]);
    wlk[4..12].copy_from_slice(&bytes[8..16]); // sigev_signo, sigev_notify
    wlk[12..16].copy_from_slice(&bytes[16..20]); // sigev_notify_thread_id
    memory.map_local(wlk).ok()
}

fn map_len(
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

/// `ITIMER_VIRTUAL`, `ITIMER_PROF`, and POSIX timers on a CPU-time clock.
fn cpu_timer(request: Request) -> bool {
    let a = request.args;
    match request.nr {
        libc::SYS_setitimer | libc::SYS_getitimer => {
            matches!(a[0] as i32, libc::ITIMER_VIRTUAL | libc::ITIMER_PROF)
        }
        libc::SYS_timer_create => is_cpu_clock(a[0] as i32),
        _ => false,
    }
}

fn is_cpu_clock(clock: i32) -> bool {
    clock < 0
        || matches!(
            clock,
            libc::CLOCK_PROCESS_CPUTIME_ID | libc::CLOCK_THREAD_CPUTIME_ID
        )
}

/// The CPU-time clocks, read from the tracee's accounting: WLK would report the supervisor's.
/// `None` leaves other clocks to WLK.
fn cpu_clock(memory: &BridgeMemory, clock: i32, tp: u64) -> Option<i64> {
    let (tgid, tid) = (memory.tgid(), memory.pid());
    let time = match clock {
        libc::CLOCK_PROCESS_CPUTIME_ID => cputime::process(tgid),
        libc::CLOCK_THREAD_CPUTIME_ID => cputime::thread(tgid, tid),
        // `MAKE_PROCESS_CPUCLOCK`/`MAKE_THREAD_CPUCLOCK`: `~pid << 3`, bit 2 for a thread.
        clock if clock < 0 => {
            if !clock >> 3 != 0 {
                // TODO(native): CPU clocks of other tasks need the virtual-to-native map.
                return Some(-(libc::EINVAL as i64));
            }
            if clock & 4 != 0 {
                cputime::thread(tgid, tid)
            } else {
                cputime::process(tgid)
            }
        }
        _ => return None,
    };
    let Some(time) = time else {
        return Some(-(libc::EINVAL as i64));
    };
    let mut ts = (time.as_secs() as i64).to_le_bytes().to_vec();
    ts.extend_from_slice(&i64::from(time.subsec_nanos()).to_le_bytes());
    Some(if crate::write_remote(memory.pid(), tp, &ts) {
        0
    } else {
        -(libc::EFAULT as i64)
    })
}

fn sleep(
    memory: &mut BridgeMemory,
    call: Request,
    clock: ClockId,
    flags: u32,
    request: u64,
    remaining: u64,
) -> Option<Syscall> {
    if flags & libc::TIMER_ABSTIME as u32 == 0
        && let Some(call) = restartable_sleep(memory, call, clock, request)
    {
        return Some(call);
    }
    let rqtp = map_or_null(memory, request, false)?;
    let rmtp = map_or_null(memory, remaining, true)?;
    Some(Syscall::ClockNanosleepTime64 {
        which_clock: clock,
        flags: TimerFlags(flags),
        rqtp: ConstKernelTimespecPtr::new(rqtp),
        rmtp: KernelTimespecPtr::new(rmtp),
    })
}

/// A relative sleep's deadline, kept while the sleep may restart: Linux's `restart_block`.
#[derive(Clone, Copy, Debug)]
struct Restart {
    nr: i64,
    args: [u64; 6],
    clock: ClockId,
    deadline: Duration,
}

static RESTARTS: LazyLock<Mutex<HashMap<libc::pid_t, Restart>>> = LazyLock::new(Default::default);

fn restarts() -> std::sync::MutexGuard<'static, HashMap<libc::pid_t, Restart>> {
    RESTARTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn now(clock: ClockId) -> Option<Duration> {
    match clock {
        ClockId::CLOCK_REALTIME => Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default(),
        ),
        // WLK's boot time is its monotonic time, which is the host's.
        ClockId::CLOCK_MONOTONIC | ClockId::CLOCK_BOOTTIME => Some(host_monotonic()),
        _ => None,
    }
}

/// A relative sleep on a wall or monotonic clock runs as an absolute WLK sleep until a deadline
/// the supervisor keeps, so an interrupted sleep that restarts without a handler sleeps only
/// what was left, and one that fails with EINTR reports it ([`settle_sleep`]).
fn restartable_sleep(
    memory: &mut BridgeMemory,
    call: Request,
    clock: ClockId,
    request: u64,
) -> Option<Syscall> {
    let now = now(clock)?;
    let mut ts = [0u8; TIMESPEC_BYTES];
    if !crate::read_remote(memory.pid(), request, &mut ts) {
        return None;
    }
    let sec = i64::from_le_bytes(ts[0..8].try_into().unwrap());
    let nsec = i64::from_le_bytes(ts[8..16].try_into().unwrap());
    if sec < 0 || !(0..1_000_000_000).contains(&nsec) {
        return None; // WLK rejects it with EINVAL.
    }
    let tid = memory.pid();
    let (nr, args) = (call.nr, call.args);
    let deadline = match restarts().get(&tid) {
        Some(restart) if restart.nr == nr && restart.args == args => restart.deadline,
        _ => now.saturating_add(Duration::new(sec as u64, nsec as u32)),
    };
    restarts().insert(
        tid,
        Restart {
            nr,
            args,
            clock,
            deadline,
        },
    );
    let mut absolute = (deadline.as_secs() as i64).to_le_bytes().to_vec();
    absolute.extend_from_slice(&i64::from(deadline.subsec_nanos()).to_le_bytes());
    let rqtp = memory.map_local(absolute).ok()?;
    memory.after(move |_, raw| {
        restarts().remove(&tid);
        raw
    });
    Some(Syscall::ClockNanosleepTime64 {
        which_clock: clock,
        flags: TimerFlags(libc::TIMER_ABSTIME as u32),
        rqtp: ConstKernelTimespecPtr::new(rqtp),
        rmtp: KernelTimespecPtr::new(0),
    })
}

/// Any other syscall by the thread ends a pending restart: Linux reruns an interrupted sleep
/// only as the thread's next call, and a handler that left with `siglongjmp` never reruns it.
pub(crate) fn note_call(request: Request) {
    let mut restarts = restarts();
    if restarts
        .get(&request.pid)
        .is_some_and(|restart| restart.nr != request.nr || restart.args != request.args)
    {
        restarts.remove(&request.pid);
    }
}

/// Forget an exited thread's pending restart.
pub(crate) fn forget(tid: libc::pid_t) {
    restarts().remove(&tid);
}

/// After an interrupted relative sleep's signals decided its end: a restart keeps the deadline
/// for the rerun, an EINTR writes the time left to `rmtp`, and anything else forgets it.
pub(crate) fn settle_sleep(request: Request, action: crate::platform::Action) {
    let mut restarts = restarts();
    let Some(restart) = restarts.get(&request.pid).copied() else {
        return;
    };
    if restart.nr != request.nr || restart.args != request.args {
        return;
    }
    if action == crate::platform::Action::Restart {
        return;
    }
    restarts.remove(&request.pid);
    drop(restarts);
    let rmtp = match request.nr {
        libc::SYS_nanosleep => request.args[1],
        _ => request.args[3],
    };
    if action == crate::platform::Action::Return(-(libc::EINTR as i64)) && rmtp != 0 {
        let left = restart
            .deadline
            .saturating_sub(now(restart.clock).unwrap_or_default());
        let mut ts = (left.as_secs() as i64).to_le_bytes().to_vec();
        ts.extend_from_slice(&i64::from(left.subsec_nanos()).to_le_bytes());
        // Linux fails the call with EFAULT then; the sleep was interrupted either way.
        let _ = crate::write_remote(request.pid, rmtp, &ts);
    }
}

/// Read `CLOCK_REALTIME` into scratch and let `finish` produce the native result from it.
fn realtime(
    memory: &mut BridgeMemory,
    finish: impl FnOnce(&BridgeMemory, i64, i64) -> i64 + 'static,
) -> Option<Syscall> {
    let tp = memory.map_scratch(vec![0; TIMESPEC_BYTES], true).ok()?;
    memory.after(move |memory, _| {
        let ts = memory.scratch(tp);
        let sec = i64::from_le_bytes(ts[0..8].try_into().unwrap_or_default());
        let nsec = i64::from_le_bytes(ts[8..16].try_into().unwrap_or_default());
        finish(memory, sec, nsec)
    });
    Some(Syscall::ClockGettime64 {
        which_clock: ClockId::CLOCK_REALTIME,
        tp: KernelTimespecPtr::new(tp),
    })
}

fn map_or_null(memory: &mut BridgeMemory, native: u64, write: bool) -> Option<u32> {
    if native == 0 {
        Some(0)
    } else {
        memory.map(native, TIMESPEC_BYTES, true, write).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restarted_sleep_keeps_its_deadline_until_it_ends() {
        let request = Request {
            pid: -42,
            nr: libc::SYS_nanosleep,
            args: [1, 0, 0, 0, 0, 0],
            sp: 0,
        };
        let restart = Restart {
            nr: request.nr,
            args: request.args,
            clock: ClockId::CLOCK_MONOTONIC,
            deadline: Duration::from_secs(5),
        };
        restarts().insert(request.pid, restart);
        settle_sleep(request, crate::platform::Action::Restart);
        assert!(restarts().contains_key(&request.pid));
        let other = Request {
            args: [2, 0, 0, 0, 0, 0],
            ..request
        };
        settle_sleep(other, crate::platform::Action::Return(0));
        assert!(
            restarts().contains_key(&request.pid),
            "another call keeps it"
        );
        settle_sleep(
            request,
            crate::platform::Action::Return(-(libc::EINTR as i64)),
        );
        assert!(!restarts().contains_key(&request.pid));

        restarts().insert(request.pid, restart);
        note_call(request);
        assert!(
            restarts().contains_key(&request.pid),
            "the rerun keeps its deadline"
        );
        note_call(other);
        assert!(
            !restarts().contains_key(&request.pid),
            "another call ends it"
        );
    }

    #[test]
    fn monotonic_matches_the_host_clock_domain() {
        let host = NativeHost::new();
        let before = host_monotonic();
        let wlk = host.monotonic();
        let after = host_monotonic();
        assert!(before <= wlk && wlk <= after);
        // Inner time plus the origin never runs ahead of host time, so a sleep until a host
        // deadline never ends early.
        assert!(host.inner.monotonic() + host.origin <= host_monotonic());
    }
}
