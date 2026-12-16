use std::{
    io,
    sync::{Arc, OnceLock},
    time::{Duration, Instant, SystemTime},
};

use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    runtime::{Handle, RuntimeFlavor},
    sync::Mutex,
    task::LocalSet,
};

use crate::{BlockingSource, ByteSink, Executor, Host, LocalFuture, Stdio, ThreadStart};

/// The host on a tokio runtime: system clocks, native deadline timers, the OS entropy
/// source, and tokio as the executor.
///
/// [`Executor::spawn_local`] uses `tokio::task::spawn_local`, so the kernel must be driven inside
/// a `tokio::task::LocalSet` (for example `LocalSet::block_on`). Blocking work runs on tokio's
/// blocking pool. Each guest thread gets its own OS thread with a `LocalSet` of its own, since
/// the futures that run guests are not `Send`, driven on the runtime of the thread that started
/// it when that is a multi-thread runtime, whose workers drive I/O for every
/// thread, so all guest threads share one runtime, its I/O driver and blocking pool. A
/// current-thread runtime drives them only while its own thread waits in it, and a guest thread
/// blocked in a syscall waits in none, so on one (or outside any runtime) a guest thread runs on
/// a multi-thread runtime the process keeps for such threads.
pub struct TokioHost {
    // Native timers and the monotonic clock use the same real clock.
    start: Instant,
    timers: OnceLock<crate::timer::Timers>,
}

impl Default for TokioHost {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            timers: OnceLock::new(),
        }
    }
}

impl Host for TokioHost {
    fn realtime(&self) -> Duration {
        // A host clock before 1970 is reported as the epoch.
        SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
    }

    fn monotonic(&self) -> Duration {
        self.start.elapsed()
    }

    fn sleep(&self, duration: Duration) -> LocalFuture<'_, ()> {
        self.sleep_until(self.monotonic().saturating_add(duration))
    }

    fn sleep_until(&self, deadline: Duration) -> LocalFuture<'_, ()> {
        self.sleep_until_range(deadline, Duration::ZERO)
    }

    fn sleep_until_range(&self, deadline: Duration, slack: Duration) -> LocalFuture<'_, ()> {
        Box::pin(async move {
            // A deadline too far out to represent never arrives.
            match self.start.checked_add(deadline) {
                Some(deadline) => {
                    self.timers
                        .get_or_init(crate::timer::Timers::new)
                        .sleep(deadline, slack)
                        .await
                }
                None => std::future::pending().await,
            }
        })
    }

    #[cfg(unix)]
    fn thread_cpu_time(&self) -> Option<Duration> {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: `ts` is a valid timespec to write, and the clock id is a constant.
        let ret = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
        (ret == 0).then(|| Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32))
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    fn thread_cpu_clock(&self) -> Option<Arc<dyn crate::ThreadCpuClock>> {
        cpu_clock::capture()
    }

    fn random(&self, buf: &mut [u8]) {
        getrandom::fill(buf).expect("the host entropy source failed");
    }

    fn executor(&self) -> &dyn Executor {
        self
    }

    /// A memfd on Linux and an unlinked POSIX shared memory object on macOS
    /// ([`wlk_pages::Memfd`]); none elsewhere.
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    fn shared_pages(&self, size: u64) -> io::Result<Arc<dyn wlk_pages::SharedPages>> {
        Ok(Arc::new(wlk_pages::Memfd::new(size)?))
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod cpu_clock {
    use std::{sync::Arc, time::Duration};

    pub(super) fn capture() -> Option<Arc<dyn crate::ThreadCpuClock>> {
        let mut id = 0;
        // SAFETY: pthread_self names this live thread and id is writable. Only the captured
        // clock id crosses threads; no pthread_t is dereferenced after capture.
        let ret = unsafe { libc::pthread_getcpuclockid(libc::pthread_self(), &mut id) };
        (ret == 0).then(|| Arc::new(CpuClock(id)) as Arc<dyn crate::ThreadCpuClock>)
    }

    struct CpuClock(libc::clockid_t);

    impl crate::ThreadCpuClock for CpuClock {
        fn read(&self) -> Option<Duration> {
            let mut ts = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            // SAFETY: this is a CPU clock id captured while its owning thread was alive, and ts
            // is writable. The caller stops reading before that thread exits.
            let ret = unsafe { libc::clock_gettime(self.0, &mut ts) };
            (ret == 0).then(|| Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32))
        }
    }
}

#[cfg(target_os = "macos")]
mod cpu_clock {
    use std::{sync::Arc, time::Duration};

    /// macOS has no clock id for another thread's CPU time, so the clock holds a send right
    /// to the calling thread's Mach port and reads it with `thread_info`.
    pub(super) fn capture() -> Option<Arc<dyn crate::ThreadCpuClock>> {
        // SAFETY: returns a new send right to the calling thread's port, owned by the clock.
        let clock = MachThreadClock(unsafe { mach::mach_thread_self() });
        crate::ThreadCpuClock::read(&clock)?;
        Some(Arc::new(clock))
    }

    /// A thread's CPU clock on macOS: a send right to its Mach port. The right keeps the port
    /// name from being reused, so a read after the thread exits fails instead of reading
    /// another thread.
    struct MachThreadClock(libc::mach_port_t);

    impl crate::ThreadCpuClock for MachThreadClock {
        /// User and system time together, in microseconds, as `thread_info` reports them.
        fn read(&self) -> Option<Duration> {
            let mut info = std::mem::MaybeUninit::<libc::thread_basic_info>::zeroed();
            let mut count = libc::THREAD_BASIC_INFO_COUNT;
            // SAFETY: the port is a send right this clock owns, `info` has room for `count`
            // integers of THREAD_BASIC_INFO, and `count` is writable.
            let ret = unsafe {
                libc::thread_info(
                    self.0,
                    libc::THREAD_BASIC_INFO as libc::thread_flavor_t,
                    info.as_mut_ptr().cast(),
                    &mut count,
                )
            };
            if ret != libc::KERN_SUCCESS {
                return None;
            }
            // SAFETY: thread_info filled the structure.
            let info = unsafe { info.assume_init() };
            let time = |t: libc::time_value_t| {
                Duration::new(
                    t.seconds as u64,
                    (t.microseconds as u32).saturating_mul(1_000),
                )
            };
            Some(time(info.user_time) + time(info.system_time))
        }
    }

    impl Drop for MachThreadClock {
        fn drop(&mut self) {
            // SAFETY: releases the send right `mach_thread_self` gave this clock.
            unsafe { mach::mach_port_deallocate(mach::mach_task_self_, self.0) };
        }
    }

    /// The Mach calls `libc` marks deprecated in favour of the `mach2` crate.
    mod mach {
        unsafe extern "C" {
            pub(super) static mach_task_self_: libc::mach_port_t;
            pub(super) fn mach_thread_self() -> libc::mach_port_t;
            pub(super) fn mach_port_deallocate(
                task: libc::mach_port_t,
                name: libc::mach_port_t,
            ) -> libc::kern_return_t;
        }
    }

    /// A macOS clock keeps its thread's port name: once the thread has exited, reads fail.
    #[test]
    fn a_mach_clock_reads_nothing_once_its_thread_exits() {
        let clock = std::thread::spawn(|| capture().unwrap()).join().unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while clock.read().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "the exited thread still reads"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Executor for TokioHost {
    fn spawn_local(&self, future: LocalFuture<'static, ()>) {
        tokio::task::spawn_local(future);
    }

    fn spawn_blocking(&self, work: Box<dyn FnOnce() + Send>) -> LocalFuture<'static, ()> {
        let handle = tokio::task::spawn_blocking(work);
        Box::pin(async move {
            if let Err(err) = handle.await {
                match err.try_into_panic() {
                    Ok(panic) => std::panic::resume_unwind(panic),
                    Err(err) => panic!("blocking host work did not run: {err}"),
                }
            }
        })
    }

    fn spawn_thread(&self, start: ThreadStart) -> io::Result<()> {
        let runtime = match Handle::try_current() {
            Ok(handle) if handle.runtime_flavor() == RuntimeFlavor::MultiThread => handle,
            _ => guest_runtime()?,
        };
        std::thread::Builder::new()
            .name("wasixv2-guest".into())
            .spawn(move || {
                let local = LocalSet::new();
                runtime.block_on(local.run_until(start()));
                // A blocked import cannot drive its local loader and reservation cleanups.
                runtime.block_on(local);
            })?;
        Ok(())
    }
}

/// The runtime of the guest threads started outside a multi-thread runtime; see [`TokioHost`].
///
/// A guest thread blocked in a syscall drives nothing ([`crate::block_on`]), so the I/O and
/// timers its syscalls wait for must be driven by threads of their own: a multi-thread
/// runtime's workers. One runtime serves every such thread for the life of the process.
fn guest_runtime() -> io::Result<Handle> {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    if let Some(runtime) = RUNTIME.get() {
        return Ok(runtime.handle().clone());
    }
    let mut built = Some(
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(std::thread::available_parallelism().map_or(2, |n| n.get().clamp(2, 4)))
            .thread_name("wasixv2-io")
            .enable_all()
            .build()?,
    );
    let runtime = RUNTIME.get_or_init(|| built.take().unwrap());
    // Another thread built one first. This may run inside a runtime, where only a background
    // shutdown may drop one.
    if let Some(extra) = built {
        extra.shutdown_background();
    }
    Ok(runtime.handle().clone())
}

impl Stdio {
    /// The host process's own stdin, stdout and stderr. Stdin is read on a thread of its own
    /// ([`BlockingSource`]), so no runtime waits for input at shutdown; stdout and stderr go
    /// through tokio.
    pub fn inherit() -> Self {
        Self {
            stdin: Arc::new(BlockingSource::new(std::io::stdin())),
            stdout: Arc::new(HostStream(Mutex::new(tokio::io::stdout()))),
            stderr: Arc::new(HostStream(Mutex::new(tokio::io::stderr()))),
        }
    }
}

struct HostStream<T>(Mutex<T>);

impl<T: AsyncWrite + Unpin + Send> ByteSink for HostStream<T> {
    // Flushed per call, so output reaches the host in the order the guest wrote it.
    fn write<'a>(&'a self, data: &'a [u8]) -> LocalFuture<'a, io::Result<usize>> {
        Box::pin(async move {
            let mut stream = self.0.lock().await;
            let n = stream.write(data).await?;
            stream.flush().await?;
            Ok(n)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        rc::Rc,
        task::{Context, Waker},
    };

    use super::*;

    #[tokio::test]
    async fn sleep_until_waits_for_the_monotonic_deadline() {
        let host = TokioHost::default();
        let deadline = host.monotonic() + Duration::from_millis(3);
        host.sleep_until(deadline).await;
        assert!(host.monotonic() >= deadline);
    }

    /// See <https://github.com/wasmerio/wasmer/pull/7062>.
    #[tokio::test]
    async fn sleeps_do_not_spawn_a_task_per_call() {
        let host = TokioHost::default();
        let runtime = Handle::current();
        let mut cx = Context::from_waker(Waker::noop());
        let mut sleeps: Vec<_> = (0..256)
            .map(|_| host.sleep(Duration::from_secs(3600)))
            .collect();
        for sleep in &mut sleeps {
            assert!(sleep.as_mut().poll(&mut cx).is_pending());
        }
        assert_eq!(runtime.metrics().num_alive_tasks(), 0);

        drop(sleeps);
        assert_eq!(runtime.metrics().num_alive_tasks(), 0);
    }

    /// `epoll_wait(0)`-style timeouts must not wait for a timer tick, and sleeps need no
    /// Tokio runtime.
    #[test]
    fn zero_sleep_is_ready_on_first_poll_without_a_runtime() {
        let host = TokioHost::default();
        let mut cx = Context::from_waker(Waker::noop());
        assert!(host.sleep(Duration::ZERO).as_mut().poll(&mut cx).is_ready());
    }

    /// LTP tst_timer_test permits 400 us plus the default 50 us task slack.
    #[tokio::test]
    async fn sleeps_do_not_add_a_millisecond_tick() {
        let host = TokioHost::default();
        let mut overshoot = Vec::new();
        for _ in 0..64 {
            let deadline = host.monotonic() + Duration::from_millis(1);
            host.sleep_until(deadline).await;
            let now = host.monotonic();
            assert!(now >= deadline);
            overshoot.push(now - deadline);
        }
        overshoot.sort();
        assert!(
            overshoot[32] < Duration::from_micros(450),
            "median overshoot: {:?}",
            overshoot[32]
        );
    }

    /// Run explicitly to compare precision, total process CPU and idle context switches.
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "timer measurement, run alone with --nocapture"]
    async fn measure_timers() {
        fn usage() -> libc::rusage {
            let mut usage = std::mem::MaybeUninit::uninit();
            // SAFETY: getrusage writes the entire object on success.
            assert_eq!(
                unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) },
                0
            );
            unsafe { usage.assume_init() }
        }
        fn cpu(usage: &libc::rusage) -> f64 {
            let seconds = usage.ru_utime.tv_sec + usage.ru_stime.tv_sec;
            let micros = usage.ru_utime.tv_usec + usage.ru_stime.tv_usec;
            seconds as f64 + micros as f64 / 1e6
        }
        let host = TokioHost::default();
        for us in [100, 1000, 10000] {
            let before = usage();
            let start = std::time::Instant::now();
            let mut overshoot = Vec::new();
            for _ in 0..200 {
                let deadline = host.monotonic() + Duration::from_micros(us);
                host.sleep_until(deadline).await;
                overshoot.push(host.monotonic().saturating_sub(deadline).as_nanos());
            }
            let after = usage();
            overshoot.sort();
            eprintln!(
                "sleep_us={us} n=200 overshoot_ns p50={} p95={} max={} wall_s={:.6} cpu_s={:.6} voluntary_cs={} involuntary_cs={}",
                overshoot[100],
                overshoot[190],
                overshoot[199],
                start.elapsed().as_secs_f64(),
                cpu(&after) - cpu(&before),
                after.ru_nvcsw - before.ru_nvcsw,
                after.ru_nivcsw - before.ru_nivcsw
            );
        }
        let before = usage();
        std::thread::sleep(Duration::from_secs(2));
        let after = usage();
        eprintln!(
            "idle_s=2 cpu_s={:.6} voluntary_cs={} involuntary_cs={}",
            cpu(&after) - cpu(&before),
            after.ru_nvcsw - before.ru_nvcsw,
            after.ru_nivcsw - before.ru_nivcsw
        );
    }

    #[tokio::test]
    async fn spawn_local_and_run_blocking() {
        let host = TokioHost::default();
        LocalSet::new()
            .run_until(async {
                let ran = Rc::new(Cell::new(false));
                let flag = ran.clone();
                host.executor()
                    .spawn_local(Box::pin(async move { flag.set(true) }));
                tokio::task::yield_now().await;
                assert!(ran.get());
                let thread = host
                    .executor()
                    .run_blocking(|| std::thread::current().id())
                    .await;
                assert_ne!(thread, std::thread::current().id());
            })
            .await;
    }

    #[test]
    fn guest_exit_drains_queued_local_cleanup() {
        let (tx, rx) = std::sync::mpsc::channel();
        TokioHost::default()
            .spawn_thread(Box::new(move || {
                Box::pin(async move {
                    tokio::task::spawn_local(async move {
                        tokio::task::yield_now().await;
                        tx.send(()).unwrap();
                    });
                })
            }))
            .unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn spawn_thread_runs_on_another_thread_with_its_own_executor() {
        let host = Arc::new(TokioHost::default());
        let (done, finished) = std::sync::mpsc::channel();
        let caller = std::thread::current().id();
        let thread_host = host.clone();
        host.spawn_thread(Box::new(move || {
            Box::pin(async move {
                let (tx, rx) = tokio::sync::oneshot::channel();
                thread_host
                    .executor()
                    .spawn_local(Box::pin(async move { tx.send(()).unwrap() }));
                rx.await.unwrap();
                thread_host.sleep(Duration::from_millis(1)).await;
                done.send(std::thread::current().id()).unwrap();
            })
        }))
        .unwrap();
        let thread = finished.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_ne!(thread, caller);
    }

    /// A guest thread started outside a multi-thread runtime that blocks in a syscall still gets
    /// its timers, which another thread drives.
    #[test]
    fn a_blocked_guest_thread_outside_a_multi_thread_runtime_gets_its_timers() {
        let host = Arc::new(TokioHost::default());
        let (done, finished) = std::sync::mpsc::channel();
        host.spawn_thread(Box::new(move || {
            Box::pin(async move {
                crate::block_on(tokio::time::sleep(Duration::from_millis(5)));
                done.send(()).unwrap();
            })
        }))
        .unwrap();
        finished.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    /// On a multi-thread runtime, a guest thread runs on that runtime, not one of its own.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn spawn_thread_shares_a_multi_thread_runtime() {
        let host = Arc::new(TokioHost::default());
        let (tx, rx) = tokio::sync::oneshot::channel();
        let thread_host = host.clone();
        host.spawn_thread(Box::new(move || {
            Box::pin(async move {
                thread_host.sleep(Duration::from_millis(1)).await;
                tx.send(Handle::current().runtime_flavor()).unwrap();
            })
        }))
        .unwrap();
        let flavor = tokio::time::timeout(Duration::from_secs(10), rx).await;
        assert_eq!(flavor.unwrap().unwrap(), RuntimeFlavor::MultiThread);
    }

    /// Another thread's clock excludes the sampler's CPU and advances when its owner runs.
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos"))]
    #[test]
    fn captured_cpu_clock_reads_the_target_thread_not_the_sampler() {
        use std::sync::mpsc;
        let (send_clock, recv_clock) = mpsc::channel();
        let (send_cpu, recv_cpu) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let host = TokioHost::default();
            send_clock.send(host.thread_cpu_clock().unwrap()).unwrap();
            wait.recv().unwrap();
            let start = host.thread_cpu_time().unwrap();
            while host.thread_cpu_time().unwrap() - start < Duration::from_millis(5) {
                std::hint::spin_loop();
            }
            send_cpu.send(host.thread_cpu_time().unwrap()).unwrap();
            wait.recv().unwrap();
        });
        let clock = recv_clock.recv().unwrap();
        let before = clock.read().unwrap();
        let main = TokioHost::default();
        let start = main.thread_cpu_time().unwrap();
        while main.thread_cpu_time().unwrap() - start < Duration::from_millis(30) {
            std::hint::spin_loop();
        }
        assert!(clock.read().unwrap() - before < Duration::from_millis(10));
        release.send(()).unwrap();
        let after = recv_cpu.recv().unwrap();
        assert!(after - before >= Duration::from_millis(5));
        assert!(clock.read().unwrap() >= after);
        // Stop reading before allowing the target thread's clock id to be reused.
        drop(clock);
        release.send(()).unwrap();
        worker.join().unwrap();
    }

    /// The thread CPU clock advances while the thread computes, and hardly while it sleeps.
    #[cfg(unix)]
    #[test]
    fn thread_cpu_time_counts_computing_not_sleeping() {
        let host = TokioHost::default();
        let start = host.thread_cpu_time().unwrap();
        let wall = std::time::Instant::now();
        let mut x = 0u64;
        while wall.elapsed() < Duration::from_millis(30) {
            x = std::hint::black_box(x.wrapping_mul(31).wrapping_add(7));
        }
        let computed = host.thread_cpu_time().unwrap() - start;
        assert!(computed >= Duration::from_millis(10), "{computed:?}");
        std::thread::sleep(Duration::from_millis(50));
        let slept = host.thread_cpu_time().unwrap() - start - computed;
        assert!(slept < Duration::from_millis(10), "{slept:?}");
    }

    #[tokio::test]
    #[should_panic(expected = "boom")]
    async fn run_blocking_resumes_panics() {
        TokioHost::default()
            .executor()
            .run_blocking(|| panic!("boom"))
            .await
    }
}
