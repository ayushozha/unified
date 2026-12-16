//! Syscall entry (`syscall_trace_enter`): what the kernel does with a call before it runs it,
//! as a [`Layer`] in front of the kernel: the current task and seccomp.

use wlk_abi::Errno;
use wlk_syscalls::MaybeFuture;
use wlk_syscalls::{Caller, Layer, SysErr, SysResult, Syscall, SyscallRet, Syscalls, dispatch};

use crate::{Kernel, process::KernelClone, ptrace::CallInfo, sync::MutexExt as _};
use std::{
    future::{Future, poll_fn},
    pin::pin,
    sync::{Arc, Mutex},
};

// A provider callback can be several VFS layers below the task that owns its wait.
// Scope its signal source to the same poll as current_task, including nested entries.
thread_local! {
    static SIGNALS: std::cell::RefCell<Option<Arc<crate::signal::TaskSignals>>> = const { std::cell::RefCell::new(None) };
}

fn with_signals<T>(signals: &Arc<crate::signal::TaskSignals>, poll: impl FnOnce() -> T) -> T {
    struct Restore(Option<Arc<crate::signal::TaskSignals>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SIGNALS.replace(self.0.take());
        }
    }
    let _restore = Restore(SIGNALS.replace(Some(signals.clone())));
    poll()
}

/// Wait for a host callback in a syscall. Interrupt only the host operation, so the
/// kernel still restores mappings, releases its locks and completes the call normally.
pub async fn killable_host_call<T>(
    work: impl Future<Output = T>,
) -> Result<T, wlk_wait::Interrupted> {
    let signals = SIGNALS.with_borrow(Clone::clone);
    match signals {
        Some(signals) => wlk_wait::interruptible(work, &signals.killable()).await,
        None => Ok(work.await),
    }
}

/// Calls in progress, in poll order. The last entry is visible in /proc/PID/syscall.
/// Reuse the task's storage instead of allocating a record per syscall.
pub(crate) type CallSlot = Arc<Mutex<CallProjection>>;

#[derive(Default)]
pub(crate) struct CallProjection {
    calls: Vec<CallRecord>,
    next: u64,
}
impl CallProjection {
    pub(crate) fn current(&self) -> Option<CallInfo> {
        self.calls.last().and_then(|record| record.info)
    }
}
struct CallRecord {
    id: u64,
    info: Option<CallInfo>,
    // Preserve the arguments presented to seccomp and ptrace until dispatch.
    spawn: Option<Box<(Syscall, KernelClone)>>,
}
pub(crate) struct CurrentCall {
    slot: CallSlot,
    id: u64,
}
impl CurrentCall {
    pub(crate) fn new(slot: CallSlot, info: Option<CallInfo>) -> Self {
        Self::presented(slot, info, None)
    }
    fn presented(
        slot: CallSlot,
        info: Option<CallInfo>,
        spawn: Option<(Syscall, KernelClone)>,
    ) -> Self {
        let mut state = slot.lock_or_recover();
        let id = state.next;
        state.next += 1;
        state.calls.push(CallRecord {
            id,
            info,
            spawn: spawn.map(Box::new),
        });
        drop(state);
        Self { slot, id }
    }
    pub(crate) fn install(&self) {
        let mut slot = self.slot.lock_or_recover();
        if let Some(at) = slot.calls.iter().rposition(|call| call.id == self.id) {
            slot.calls[at..].rotate_left(1);
        }
    }
}
impl Drop for CurrentCall {
    fn drop(&mut self) {
        let mut slot = self.slot.lock_or_recover();
        if let Some(at) = slot.calls.iter().rposition(|call| call.id == self.id) {
            slot.calls.remove(at);
        }
    }
}

/// The registers of a call as riscv32 makes it, without reading guest memory: `thread_spawn` is
/// `clone3` with its `clone_args` and their size. [`Kernel::present`] refines this for a call a
/// tracer or seccomp sees.
fn call_regs(call: &Syscall) -> Option<Regs> {
    match *call {
        Syscall::ThreadSpawn {
            args, args_size, ..
        } => Some((
            NR_CLONE3,
            [u64::from(args.addr()), u64::from(args_size), 0, 0, 0, 0],
        )),
        _ => Some((call.nr()?, call.args())),
    }
}

/// A syscall number and its six registers.
type Regs = (u32, [u64; 6]);

/// What `/proc/<pid>/syscall` shows of the call while it runs.
fn call_info(regs: Option<Regs>) -> Option<CallInfo> {
    regs.map(|(nr, args)| CallInfo {
        nr,
        args,
        ..Default::default()
    })
}

/// `clone`'s riscv32 number, which `thread_spawn` is seen as when `clone` can ask for the same.
pub(crate) const NR_CLONE: u32 = 220;
/// `clone3`'s riscv32 number, which `thread_spawn` is seen as otherwise.
const NR_CLONE3: u32 = 435;

/// A call as a tracer and seccomp see it, and what the entry decoded to present it so.
struct Presented {
    regs: Option<Regs>,
    spawn: Option<KernelClone>,
}

/// The kernel's syscall entry: runs [`Kernel::syscall_entry`] before each call a tracer or
/// seccomp may see, then hands the calls it lets through to the layer `L` in front of the
/// kernel (a tracer, or [`Dispatch`]). Any other call goes to `L` as it is, when it is built.
///
/// It wraps that layer rather than being stacked as one more [`Layered`]: each layer nests the
/// futures of every call once more, which debug builds pay for in stack.
///
/// [`Layered`]: wlk_syscalls::Layered
#[derive(Clone, Copy, Debug, Default)]
pub struct SyscallEntry<L = Dispatch>(pub L);

impl<L: Layer<Kernel>> Layer<Kernel> for SyscallEntry<L> {
    fn lookup_host<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        name: &'a str,
        port: Option<u16>,
        next: &'a Kernel,
    ) -> Option<wlk_syscalls::LocalFuture<'a, SysResult<Vec<std::net::IpAddr>>>> {
        // An ordinary guest DNS path must pass through each observable/filtered syscall.
        let constrained = move || next.seccomp_active(caller.task()) || next.tracees.used();
        if constrained() {
            return None;
        }
        let mut future = self.0.lookup_host(caller, name, port, next)?;
        Some(Box::pin(async move {
            let status = next.task_ref(caller.task(), |task| task.signals.status.clone());
            status
                .during(
                    wlk_wait::TaskState::Uninterruptible,
                    wlk_syscalls::as_task(
                        caller.task(),
                        poll_fn(move |cx| {
                            // Recheck on every poll and after completion. Never replay a selected
                            // provider operation if tracing/filtering was installed while it waited.
                            if constrained() {
                                return std::task::Poll::Ready(Err(Errno::EPERM.into()));
                            }
                            let result = future.as_mut().poll(cx);
                            if constrained() {
                                std::task::Poll::Ready(Err(Errno::EPERM.into()))
                            } else {
                                result
                            }
                        }),
                    ),
                )
                .await
        }))
    }

    fn call<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        call: Syscall,
        next: &'a Kernel,
    ) -> MaybeFuture<'a, SysResult<SyscallRet>> {
        let task = caller.task();
        // `seccomp_active` and the call's slot, in one lookup.
        let slot = next.task_ref(task, |t| (!t.seccomp.active()).then(|| t.syscall.clone()));
        let Some(slot) = slot.filter(|_| !next.tracees.used()) else {
            return self.traced(caller, call, next);
        };
        // Neither a tracer nor seccomp sees the call, so `syscall_entry` would run it as it is
        // and no tracer would stop at its exit. The layer selects its body now, inside the
        // entry's scope, and a body that does not wait ends here, without a future.
        let current = CurrentCall::new(slot, call_info(call_regs(&call)));
        // The typed wasm import keeps its return type, as a traced call's does.
        let typed =
            move |ret: SysResult<SyscallRet>| ret.map(|ret| call.ret_from_raw(ret.to_raw()));
        match wlk_syscalls::with_task(task, || self.0.call(caller, call, next)) {
            MaybeFuture::Ready(ret) => {
                // The body and its references to files are gone: retry as a traced call's end.
                drop(RetryCollections(next));
                MaybeFuture::Ready(typed(ret))
            }
            mut body => {
                let signals = next.task_ref(task, |t| t.signals.clone());
                let status = signals.status.clone();
                MaybeFuture::Future(Box::pin(async move {
                    // Declared first, so dropped last, as in a traced call.
                    let _collect = RetryCollections(next);
                    // The same scope as a traced call's, around the body's every poll.
                    let ret = status
                        .during(
                            wlk_wait::TaskState::Uninterruptible,
                            wlk_syscalls::as_task(
                                task,
                                poll_fn(move |cx| {
                                    current.install();
                                    with_signals(&signals, || {
                                        std::pin::Pin::new(&mut body).poll(cx)
                                    })
                                }),
                            ),
                        )
                        .await;
                    typed(ret)
                }))
            }
        }
    }
}

impl<L: Layer<Kernel>> SyscallEntry<L> {
    /// A call a tracer or seccomp may see: entry, the call, and exit, all in its first poll.
    fn traced<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        call: Syscall,
        next: &'a Kernel,
    ) -> MaybeFuture<'a, SysResult<SyscallRet>> {
        MaybeFuture::Future(Box::pin(next.traced(caller, call, None, move |run| {
            self.0.call(caller, run, next)
        })))
    }
}

impl Kernel {
    /// Entry, the call `run` makes of what entry lets through, and exit, for a call a tracer or
    /// seccomp may see. `regs` overrides how the call is presented ([`Kernel::present`]).
    async fn traced<'a, F>(
        &'a self,
        caller: &'a Caller<'_>,
        call: Syscall,
        regs: Option<Regs>,
        run: impl FnOnce(Syscall) -> F,
    ) -> SysResult<SyscallRet>
    where
        F: Future<Output = SysResult<SyscallRet>>,
    {
        // Declared first, so dropped last: after the call's own references to files, on
        // completion or cancellation alike, a Unix socket cycle a close left while this
        // call held one of its sockets can be collected.
        let _collect = RetryCollections(self);
        let (slot, signals) =
            self.task_ref(caller.task(), |t| (t.syscall.clone(), t.signals.clone()));
        // A pending VFS operation or kernel lock sleeps uninterruptibly. Wait primitives
        // below supply their specific state, as Linux's prepare_to_wait does.
        signals
            .status
            .during(
                wlk_wait::TaskState::Uninterruptible,
                wlk_syscalls::as_task(caller.task(), async {
                    let presented = match regs {
                        Some(regs) => Presented {
                            regs: Some(regs),
                            spawn: None,
                        },
                        None => self.present(caller, &call).await,
                    };
                    // fs/proc/base.c `proc_pid_syscall`: retain the call while suspended, including
                    // syscall-exit tracing. Drop clears it on both completion and cancellation.
                    let current = CurrentCall::presented(
                        slot,
                        call_info(presented.regs),
                        presented.spawn.map(|args| (call, args)),
                    );
                    let mut body = pin!(async {
                        let traced = self.tracees.used();
                        let ret = match self.syscall_entry(caller, &call, presented.regs).await {
                            Entry::Done(ret) => ret,
                            Entry::Run(changed) => run(changed).await,
                        };
                        let ret = if traced {
                            self.syscall_exit(caller, &call, ret).await
                        } else {
                            ret
                        };
                        // The typed wasm import keeps its return type even if ptrace changed the syscall.
                        ret.map(|ret| call.ret_from_raw(ret.to_raw()))
                    });
                    poll_fn(|cx| {
                        current.install();
                        with_signals(&signals, || body.as_mut().poll(cx))
                    })
                    .await
                }),
            )
            .await
    }

    /// How a tracer and seccomp see `call`. `thread_spawn` is seen as the `clone` that asks for
    /// the same task whenever there is one ([`KernelClone::clone_regs`]), so that a filter can
    /// check its flags in a register, and as `clone3` otherwise, or when its arguments cannot be
    /// read or are invalid, which the call then reports if it is let through. The arguments are
    /// read once, here, for the call to use ([`Kernel::entry_spawn_args`]).
    async fn present(&self, caller: &Caller<'_>, call: &Syscall) -> Presented {
        let regs = call_regs(call);
        let Syscall::ThreadSpawn {
            args,
            args_size,
            start,
            start_size,
        } = *call
        else {
            return Presented { regs, spawn: None };
        };
        match self
            .thread_spawn_args(caller, args, args_size, start, start_size)
            .await
        {
            Ok(spawn) => Presented {
                regs: spawn.clone_regs().map(|args| (NR_CLONE, args)).or(regs),
                spawn: Some(spawn),
            },
            Err(_) => Presented { regs, spawn: None },
        }
    }

    /// The arguments the entry of the running `thread_spawn` call `call` read to present it,
    /// if it did ([`Kernel::present`]).
    pub(crate) fn entry_spawn_args(
        &self,
        task: wlk_syscalls::TaskId,
        call: &Syscall,
    ) -> Option<KernelClone> {
        let slot = self.task_ref(task, |t| t.syscall.clone());
        let mut slot = slot.lock_or_recover();
        let spawn = &mut slot.calls.last_mut()?.spawn;
        if &spawn.as_ref()?.0 != call {
            return None;
        }
        Some(spawn.take()?.1)
    }

    /// [`wlk_syscalls::Control::spawn_thread`]: an ABI adapter's thread creation is a syscall
    /// of its guest, so a tracer and seccomp see it as the `clone(flags, arg, parent_tid, tls,
    /// child_tid)` it was before `thread_spawn` took `clone_args`. If a tracer changes the call,
    /// the changed call runs instead.
    pub(crate) async fn spawn_request(
        &self,
        caller: &Caller<'_>,
        request: wlk_syscalls::ThreadSpawn,
    ) -> SysResult<i32> {
        let args = KernelClone {
            flags: wlk_abi::CloneFlags(request.flags),
            exit_signal: request.exit_signal,
            pidfd: request.parent_tid,
            parent_tid: request.parent_tid,
            child_tid: request.child_tid,
            stack: 0,
            tls: request.tls,
            set_tid: Vec::new(),
            start: Some(request.start),
            cgroup: 0,
        };
        if !self.seccomp_active(caller.task()) && !self.tracees.used() {
            return self.spawn_decoded(caller, args).await;
        }
        let regs = [
            request.flags | request.exit_signal,
            u64::from(request.start.arg),
            u64::from(request.parent_tid),
            u64::from(request.tls),
            u64::from(request.child_tid),
            0,
        ];
        let Some(presented) = Syscall::from_regs(NR_CLONE, regs) else {
            unreachable!("clone decodes from any registers");
        };
        let ret = self
            .traced(
                caller,
                presented,
                Some((NR_CLONE, regs)),
                |run| async move {
                    if run == presented {
                        let tid = self.spawn_decoded(caller, args).await?;
                        Ok(presented.ret_from_raw(i64::from(tid)))
                    } else {
                        dispatch(self, caller, run).await
                    }
                },
            )
            .await;
        ret.map(|ret| ret.to_raw() as i32)
    }
}

/// Retries the Unix socket collections a call's references held up, when dropped.
struct RetryCollections<'a>(&'a Kernel);

impl Drop for RetryCollections<'_> {
    fn drop(&mut self) {
        // Every network namespace shares the initial one's Unix sockets in flight.
        self.0.init_ns.net.unix_names.inflight.retry();
    }
}

/// The layer that only runs the call.
#[derive(Clone, Copy, Debug, Default)]
pub struct Dispatch;

impl<S: Syscalls> Layer<S> for Dispatch {
    fn lookup_host<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        name: &'a str,
        port: Option<u16>,
        next: &'a S,
    ) -> Option<wlk_syscalls::LocalFuture<'a, SysResult<Vec<std::net::IpAddr>>>> {
        next.lookup_host(caller, name, port)
    }

    fn call<'a>(
        &'a self,
        caller: &'a Caller<'_>,
        call: Syscall,
        next: &'a S,
    ) -> MaybeFuture<'a, SysResult<SyscallRet>> {
        dispatch(next, caller, call)
    }
}

enum Entry {
    Run(Syscall),
    Done(SysResult<SyscallRet>),
}

impl Kernel {
    /// The syscall registers after a tracer stop (kernel/entry/common.c syscall_trace_enter).
    fn ptrace_regs(&self, task: wlk_syscalls::TaskId) -> Option<crate::ptrace::CallInfo> {
        if !self.tracees.used() {
            return None;
        }
        self.task_signals(task)
            .group()
            .with_trace(task, |t| t.call.filter(|_| t.call_set))
            .flatten()
    }

    /// Syscall entry after Linux's syscall_trace_enter: the tracer can replace or skip the
    /// call, then seccomp sees its new registers, and can stop it for another tracer edit.
    ///
    /// The call is seen as riscv32 makes it, `regs`: the table's number and its six registers.
    /// The extensions that are no syscall on Linux (`None`) pass, but `thread_spawn`, which is
    /// `clone3` with `CLONE_VM`, is seen as `clone` or `clone3` ([`Kernel::present`]).
    async fn syscall_entry(
        &self,
        caller: &Caller<'_>,
        call: &Syscall,
        regs: Option<Regs>,
    ) -> Entry {
        let Some(presented @ (nr, args)) = regs else {
            return Entry::Run(*call);
        };
        // `syscall_trace_enter`: the tracer sees the call first, then seccomp filters it,
        // unless the tracer suspended seccomp (`PTRACE_O_SUSPEND_SECCOMP`).
        if self.ptrace_syscall_entry(caller, nr, args).await {
            return Entry::Done(Err(Errno::ENOSYS.into()));
        }
        let (nr, args) = self
            .ptrace_regs(caller.task())
            .map_or((nr, args), |r| (r.nr, r.args));
        if nr == u32::MAX {
            return Entry::Done(Err(Errno::ENOSYS.into()));
        }
        let suspended = self
            .trace_link(caller.task())
            .is_some_and(|link| link.has(wlk_abi::PtraceOptions::PTRACE_O_SUSPEND_SECCOMP));
        if !suspended && let Some(ret) = self.secure_computing(caller, call, nr, args).await {
            return Entry::Done(ret);
        }
        // Decode after filtering: seccomp also sees unknown syscall numbers and may deny
        // them with its own errno before dispatch would return ENOSYS.
        match self.ptrace_regs(caller.task()) {
            // A presented call the tracer left as it was is still that call.
            Some(changed) if (changed.nr, changed.args) == presented => Entry::Run(*call),
            Some(regs) => match Syscall::from_regs(regs.nr, regs.args) {
                Some(call) => Entry::Run(call),
                None => Entry::Done(Err(Errno::ENOSYS.into())),
            },
            None => Entry::Run(*call),
        }
    }

    /// `syscall_exit_work`: a traced task's tracer sees the call's end, unless the task is
    /// on its way out (an `exit`, a fatal signal), as Linux never returns from those.
    async fn syscall_exit(
        &self,
        caller: &Caller<'_>,
        call: &Syscall,
        ret: SysResult<SyscallRet>,
    ) -> SysResult<SyscallRet> {
        let task = caller.task();
        if self.exiting_task(task) || self.trace_link(task).is_none() {
            return ret;
        }
        let raw = match &ret {
            Ok(ret) => ret.to_raw(),
            Err(SysErr::Errno(errno)) => -i64::from(errno.0),
            Err(SysErr::NamespaceBoundary) => -i64::from(Errno::ENOENT.0),
            Err(SysErr::NamespaceMutation) => -i64::from(Errno::EACCES.0),
            // The `-ERESTART*` codes a tracer sees for an interrupted call.
            Err(SysErr::Restart) => -512,
            Err(SysErr::RestartNoIntr) => -513,
            Err(SysErr::RestartNoHand) => -514,
            Err(SysErr::RestartBlock) => -516,
            // An engine exception has no Linux return register for a tracer to edit.
            Err(SysErr::GuestUnwind) => return ret,
        };
        self.ptrace_syscall_exit(task, raw).await;
        let changed = self
            .task_signals(task)
            .group()
            .with_trace(task, |t| {
                t.call.filter(|_| t.call_set).and_then(|call| call.ret)
            })
            .flatten();
        match changed {
            Some(raw) if (-4095..0).contains(&raw) => Err(Errno(-raw as i32).into()),
            Some(raw) => Ok(call.ret_from_raw(raw)),
            None => ret,
        }
    }
}
