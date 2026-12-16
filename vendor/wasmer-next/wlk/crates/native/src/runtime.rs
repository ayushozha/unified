//! Async WLK dispatch loop for the synchronously ptraced native tasks.

use std::{
    collections::{HashMap, HashSet},
    io,
    sync::{Arc, Mutex},
    time::Duration,
};

use wlk_syscalls::{Control, GuestAction};

use crate::{
    AliasRegistry, BridgeMemory, DispatchCompletion, exec, handle_request,
    platform::{self, Action, Event},
    scheduler::{self, Scheduler, SpawnKind},
};

/// The longest the supervisor sleeps without an event: WLK work for tasks running native code
/// (a timer's signal) has no event of its own.
const IDLE_TICK: Duration = Duration::from_millis(5);

/// How often tasks parked in WLK calls are checked for host signals Linux holds for them.
const PARKED_CHECK: Duration = Duration::from_millis(20);

/// Drive native ptrace events and WLK syscall futures on the tracer's original OS thread.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_supervisor(
    child: &mut platform::Child,
    kernel: Arc<wlk_kernel::Kernel>,
    scheduler: &mut Scheduler,
    aliases: Arc<Mutex<AliasRegistry>>,
    trace: bool,
    program: String,
    forwarded: &std::os::fd::OwnedFd,
    children: &std::os::fd::OwnedFd,
) -> io::Result<i32> {
    use std::os::fd::AsRawFd;
    // SAFETY: both signalfds are borrowed from the caller and outlive this loop.
    let forwarded_ready = unsafe { tokio::io::unix::AsyncFd::register(forwarded.as_raw_fd())? };
    let children_ready = unsafe { tokio::io::unix::AsyncFd::register(children.as_raw_fd())? };
    let mut joined_early = std::collections::VecDeque::new();
    let mut work = tokio::task::JoinSet::new();
    let mut woken = HashSet::<(libc::pid_t, i32)>::new();
    let mut next_parked_check = std::time::Instant::now();
    let mut inflight = HashMap::<libc::pid_t, tokio::task::AbortHandle>::new();
    let mut images = HashMap::<libc::pid_t, exec::NativeImage>::new();
    let mut child_settid = HashMap::<libc::pid_t, bool>::new();
    let mut newborn_stops = HashSet::<libc::pid_t>::new();
    let mut newborn_args = HashMap::<libc::pid_t, [u64; 6]>::new();
    let mut pending_exit_mm = HashSet::new();
    let mut deferred_exits = HashSet::<libc::pid_t>::new();
    // Gone threads of groups exiting natively, whose WLK exits wait for the whole group.
    let mut group_exits = HashMap::<u64, Vec<(libc::pid_t, crate::scheduler::TaskRecord)>>::new();
    // Signals the wait below read from the forwarded signalfd, for the next loop turn.
    let mut forwarded_signals = Vec::new();
    let mut root_status = None;
    let synthesized = crate::signal::Synthesized::default();

    child.set_trace(trace);
    // Child::spawn consumed the initial SIGSTOP while installing ptrace options.
    child.resume(child.root_pid(), Action::Native)?;

    while !child.is_done() {
        let mut progressed = false;

        if let Some(event) = child.poll_event()? {
            progressed = true;
            match event {
                Event::Seccomp(request) => {
                    if images.contains_key(&request.pid) {
                        // TODO(native): restore the pre-exec WLK image if staging a committed
                        // native exec fails before Linux reports PTRACE_EVENT_EXEC.
                        return Err(io::Error::other(format!(
                            "native exec for task {} failed after WLK committed the new image",
                            request.pid
                        )));
                    }
                    let Some(record) = scheduler.task(request.pid) else {
                        child.resume(request.pid, Action::Return(-(libc::ENOSYS as i64)))?;
                        continue;
                    };
                    if matches!(request.nr, libc::SYS_execve | libc::SYS_execveat)
                        && !crate::exec_single_threaded(scheduler, record.mm_id)
                    {
                        child.resume(request.pid, Action::Return(-(libc::ENOSYS as i64)))?;
                        continue;
                    }
                    if inflight.contains_key(&request.pid) {
                        return Err(io::Error::other(format!(
                            "native task {} entered seccomp with WLK work still pending",
                            request.pid
                        )));
                    }

                    let kernel = kernel.clone();
                    let aliases = aliases.clone();
                    // Trace lines name the guest thread, which tells processes and threads apart.
                    let program = if trace {
                        format!("{program}[{}:{}]", record.vpid, record.vtid)
                    } else {
                        program.clone()
                    };
                    let synthesized = synthesized.clone();
                    let abort = work.spawn_local(async move {
                        handle_request(
                            kernel,
                            record.task,
                            record.mm_id,
                            aliases,
                            request,
                            trace,
                            program,
                            synthesized,
                        )
                        .await
                    });
                    inflight.insert(request.pid, abort);
                }
                Event::Birth {
                    parent,
                    child: native_child,
                    kind,
                } => {
                    let parent_record = scheduler
                        .task(parent)
                        .ok_or_else(|| io::Error::other("ptrace clone parent has no WLK task"))?;
                    let approval =
                        scheduler.birth(parent, native_child, kind).ok_or_else(|| {
                            io::Error::other("native clone did not match an approved WLK spawn")
                        })?;
                    if approval.kind == SpawnKind::Process {
                        crate::device::inherit(parent_record.mm_id as libc::pid_t, native_child);
                        aliases
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .clone_mm(parent_record.mm_id, native_child as u64);
                    }
                    if child_settid.remove(&parent).unwrap_or(false) {
                        write_child_tid(native_child, approval.native_args[3], approval.child_tid)?;
                    }
                    if newborn_stops.remove(&native_child) {
                        if let Some(args) = approval.restore_args {
                            child.restore_args(native_child, args)?;
                        }
                        child.resume(native_child, Action::Native)?;
                    } else if let Some(args) = approval.restore_args {
                        newborn_args.insert(native_child, args);
                    }
                    // Keep the syscall-exit stop so the host child ID can be replaced with WLK's ID.
                    child.resume(parent, Action::NativeSyscall(approval.native_args))?;
                }
                Event::SyscallExit { pid, result } => {
                    if images.contains_key(&pid) {
                        if result < 0 {
                            images.remove(&pid);
                            // Let ExitStop's normal cleanup synthesize the WLK exit, exit_mm,
                            // and release exactly once after the native task is stopped.
                            child.resume(pid, Action::Signal(libc::SIGKILL))?;
                        } else {
                            child.continue_syscall(pid)?;
                        }
                    } else if let Some(approval) = scheduler.syscall_exit(pid) {
                        if result < 0 {
                            kernel.abort_thread(approval.child_task);
                        }
                        if let Some(args) = approval.restore_args {
                            child.restore_args(pid, args)?;
                        }
                        child.set_syscall_result(
                            pid,
                            if result < 0 {
                                result
                            } else {
                                i64::from(approval.returned_id)
                            },
                        )?;
                    } else if result < 0 {
                        if let Some(approval) = scheduler.failed_syscall(pid) {
                            kernel.abort_thread(approval.child_task);
                            if let Some(args) = approval.restore_args {
                                child.restore_args(pid, args)?;
                            }
                        }
                        child.set_syscall_result(pid, result)?;
                    } else {
                        child.continue_syscall(pid)?;
                    }
                }
                Event::Exec { pid } => {
                    // The new image's close-on-exec twins are gone; the others are planted again.
                    if let Some(record) = scheduler.task(pid) {
                        crate::device::forget(record.mm_id as libc::pid_t);
                    }
                    if images.remove(&pid).is_some()
                        && let Some(record) = scheduler.task(pid)
                    {
                        aliases
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .clear_mm(record.mm_id);
                    }
                    child.resume(pid, Action::Native)?;
                }
                Event::ExitStop { pid, wait_status } => {
                    synthesized
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(&pid);
                    let leader_code = scheduler
                        .task(pid)
                        .and_then(|record| crate::leader_exits().code(record.mm_id));
                    if leader_code.is_some() {
                        // In a group exiting natively, each thread's WLK exit waits until Linux
                        // reports it gone, so the last one, which makes the process a WLK
                        // zombie, runs after Linux has released the address space; this holds
                        // whichever thread is last, also when the leader left first.
                        deferred_exits.insert(pid);
                    } else if let Some(record) = scheduler.task(pid) {
                        scheduler.mark_exit(pid);
                        // cleanup_kernel_task drains remaining WLK work and performs exit_mm
                        // while the native address space is still available at this ptrace stop.
                        pending_exit_mm.remove(&record.task);
                        crate::cleanup_kernel_task(
                            &kernel,
                            pid,
                            record,
                            aliases.clone(),
                            leader_code.map_or_else(
                                || crate::NativeExit::from_wait_status(wait_status),
                                crate::NativeExit::Code,
                            ),
                        )
                        .await;
                    }
                    child.continue_exit(pid)?;
                }
                Event::NewbornStop { pid } => {
                    if scheduler.task(pid).is_some() {
                        if let Some(args) = newborn_args.remove(&pid) {
                            child.restore_args(pid, args)?;
                        }
                        child.resume(pid, Action::Native)?;
                    } else {
                        // Linux may report the newborn's initial stop before the parent's birth event.
                        newborn_stops.insert(pid);
                    }
                }
                Event::SignalStop {
                    pid,
                    signal: libc::SIGCHLD,
                } => {
                    // WLK's child notifications arrive as SIGCHLDs the supervisor sent; the
                    // host's own, for a tracee it reaps, would duplicate them.
                    let ours = synthesized
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(&pid);
                    let action = if ours {
                        Action::Signal(libc::SIGCHLD)
                    } else {
                        Action::Native
                    };
                    child.resume(pid, action)?;
                }
                Event::SignalStop { pid, signal } => {
                    child.resume(pid, Action::Signal(signal))?;
                }
                Event::Gone { pid, status } => {
                    crate::clock::forget(pid);
                    crate::signal::forget_thread(pid);
                    synthesized
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(&pid);
                    if let Some(abort) = inflight.remove(&pid) {
                        abort.abort();
                    }
                    if let Some(record) = scheduler.task(pid)
                        && pid as u64 == record.mm_id
                    {
                        crate::device::forget(pid);
                    }
                    let deferred = deferred_exits.remove(&pid);
                    let record = scheduler.task(pid);
                    // A thread of a group exiting natively joins the group's WLK exit even when
                    // Linux reported no exit stop for it (a thread the group exit caught before
                    // it was ever stopped), or the process would never exit in WLK and keep its
                    // descriptors open.
                    let exiting = record
                        .is_some_and(|record| crate::leader_exits().code(record.mm_id).is_some());
                    if (deferred || exiting)
                        && let Some(record) = record
                    {
                        group_exits
                            .entry(record.mm_id)
                            .or_default()
                            .push((pid, record));
                    }
                    // A group exiting natively has its threads' WLK exits held until all of
                    // them are gone, so the last one, which makes the process a WLK zombie,
                    // runs after Linux released the address space, whichever thread held it.
                    if let Some(record) = record
                        && !scheduler
                            .tasks()
                            .any(|(other, task)| other != pid && task.mm_id == record.mm_id)
                    {
                        let code = crate::leader_exits().finish(record.mm_id);
                        for (native, exited) in
                            group_exits.remove(&record.mm_id).unwrap_or_default()
                        {
                            // A task WLK no longer has (a leader that left first, reaped with
                            // its zombie) needs no exit.
                            if let Some(code) = code
                                && wlk_syscalls::Control::snapshot_descriptors(
                                    kernel.as_ref(),
                                    exited.task,
                                    &[],
                                )
                                .is_ok()
                            {
                                crate::cleanup_kernel_task(
                                    &kernel,
                                    native,
                                    exited,
                                    aliases.clone(),
                                    crate::NativeExit::Code(code),
                                )
                                .await;
                            }
                        }
                    }
                    images.remove(&pid);
                    if scheduler.is_root(pid) {
                        root_status = Some(status);
                    }
                    scheduler.remove(pid);
                }
            }
        }

        while let Some(joined) = joined_early.pop_front().or_else(|| work.try_join_next()) {
            progressed = true;
            match joined {
                Ok(Ok(completion)) => {
                    inflight.remove(&completion.native);
                    woken.retain(|(native, _)| *native != completion.native);
                    // The call is over: a signal raised to wake it that WLK did not frame must
                    // not suppress a later real one.
                    crate::signal::forget_thread(completion.native);
                    finish_dispatch(
                        completion,
                        child,
                        &kernel,
                        scheduler,
                        &aliases,
                        &mut images,
                        &mut child_settid,
                        &mut pending_exit_mm,
                    )
                    .await?;
                }
                Ok(Err(error)) => return Err(error),
                Err(error) if error.is_cancelled() => {}
                Err(error) => {
                    return Err(io::Error::other(format!(
                        "WLK syscall worker failed: {error}"
                    )));
                }
            }
        }

        let mut signals = std::mem::take(&mut forwarded_signals);
        signals.extend(crate::signal::received(forwarded));
        for signal in signals {
            progressed = true;
            let tasks: Vec<_> = scheduler
                .tasks()
                .filter(|(_, record)| !record.exit_seen)
                .collect();
            let root = tasks
                .iter()
                .copied()
                .find(|(native, _)| scheduler.is_root(*native));
            crate::signal::forward(&kernel, &tasks, root, aliases.clone(), signal).await;
        }
        if std::time::Instant::now() >= next_parked_check {
            next_parked_check = std::time::Instant::now() + PARKED_CHECK;
            let parked: Vec<_> = inflight.keys().copied().collect();
            for native in parked {
                let Some(record) = scheduler.task(native) else {
                    continue;
                };
                for signal in crate::signal::parked_pending(native) {
                    if woken.insert((native, signal)) {
                        crate::signal::wake_parked(
                            &kernel,
                            record,
                            native,
                            aliases.clone(),
                            signal,
                        )
                        .await;
                    }
                }
            }
        }

        let running = scheduler
            .tasks()
            .filter(|(native, record)| {
                !record.exit_seen && !inflight.contains_key(native) && !images.contains_key(native)
            })
            .map(|(native, record)| {
                let thread = crate::signal::NativeThread {
                    tgid: record.mm_id as libc::pid_t,
                    tid: native,
                };
                (record.task, thread)
            })
            .collect::<Vec<_>>();
        for exited in crate::signal::deliver_to_running(&kernel, running.into_iter(), &synthesized)
        {
            scheduler.mark_exit(exited);
        }

        if child.is_done() {
            break;
        }
        if progressed {
            // Let the WLK syscall futures this iteration spawned run on this thread.
            tokio::task::yield_now().await;
        } else {
            // Nothing to do until a tracee stops or exits (SIGCHLD), a WLK call completes, the
            // supervisor gets a signal to forward, or the tick for WLK work that targets tasks
            // running native code (a timer's signal) and the parked-task check.
            tokio::select! {
                biased;
                // Readiness is cleared only by the read that found the signalfd empty, so a
                // signal that arrives meanwhile wakes the next wait.
                ready = children_ready.readable() => {
                    if let Ok(mut ready) = ready {
                        let _ = ready.try_io(|_| {
                            crate::signal::received(children);
                            Err::<(), _>(io::ErrorKind::WouldBlock.into())
                        });
                    }
                }
                Some(joined) = work.join_next(), if !work.is_empty() => {
                    joined_early.push_back(joined);
                }
                ready = forwarded_ready.readable() => {
                    if let Ok(mut ready) = ready {
                        let _ = ready.try_io(|_| {
                            forwarded_signals.extend(crate::signal::received(forwarded));
                            Err::<(), _>(io::ErrorKind::WouldBlock.into())
                        });
                    }
                }
                () = tokio::time::sleep(IDLE_TICK) => {}
            }
        }
    }

    work.abort_all();
    while work.join_next().await.is_some() {}
    if trace {
        eprintln!(
            "[wlk-native] supervised {} native task(s); {} stop(s) caught by waiting for a tracee \
             that the wildcard wait missed",
            scheduler.tasks().count(),
            child.missed_stops()
        );
    }
    root_status.ok_or_else(|| io::Error::other("native root process exited without a status"))
}

#[allow(clippy::too_many_arguments)]
async fn finish_dispatch(
    completion: DispatchCompletion,
    child: &mut platform::Child,
    kernel: &wlk_kernel::Kernel,
    scheduler: &mut Scheduler,
    aliases: &Arc<Mutex<AliasRegistry>>,
    images: &mut HashMap<libc::pid_t, exec::NativeImage>,
    child_settid: &mut HashMap<libc::pid_t, bool>,
    pending_exit_mm: &mut HashSet<wlk_syscalls::TaskId>,
) -> io::Result<()> {
    let DispatchCompletion {
        native,
        task,
        action,
        child_settid: settid,
        pending,
        spawn,
        image,
        exit_call,
    } = completion;
    let execing = image.is_some();

    if exit_call
        || pending
            .iter()
            .any(|action| matches!(action, GuestAction::Exit(_)))
    {
        scheduler.mark_exit(native);
    }

    for action in &pending {
        match *action {
            GuestAction::Exit(_) => {
                if let Some(native_task) = native_task_for(scheduler, task) {
                    scheduler.mark_exit(native_task);
                }
            }
            GuestAction::ExitMm { task: exiting } => {
                if native_task_for(scheduler, exiting).is_some() {
                    if execing && exiting == task {
                        if let Some(record) = scheduler.task(native) {
                            run_exit_mm(kernel, native, record, aliases.clone()).await;
                        }
                    } else {
                        pending_exit_mm.insert(exiting);
                    }
                } else {
                    return Err(io::Error::other(format!(
                        "WLK requested exit_mm for unknown task {}",
                        exiting.0
                    )));
                }
            }
            GuestAction::Exec { .. }
            | GuestAction::Fork { .. }
            | GuestAction::StartThread { .. } => {}
            _ => {
                // Signals were delivered in handle_request. TODO(native): route group stops
                // (GuestAction::Stopped) to native job control.
            }
        }
    }

    if let Some(approval) = spawn {
        child_settid.insert(native, settid);
        scheduler.approve(native, approval);
    }

    let resume = if let Some(image) = image {
        if let Some(argv) = &image.launch_argv {
            child.exec_image_with_argv(native, &image.path, Some(argv))?;
        } else {
            child.exec_image(native, &image.path)?;
        }
        images.insert(native, image);
        return child.continue_syscall(native);
    } else {
        action
    };
    child.resume(native, resume)
}

fn native_task_for(scheduler: &Scheduler, task: wlk_syscalls::TaskId) -> Option<libc::pid_t> {
    scheduler
        .tasks()
        .find_map(|(native, record)| (record.task == task).then_some(native))
}

async fn run_exit_mm(
    kernel: &wlk_kernel::Kernel,
    native: libc::pid_t,
    record: scheduler::TaskRecord,
    aliases: Arc<Mutex<AliasRegistry>>,
) {
    use wlk_syscalls::{Caller, ExitMm};

    let memory = BridgeMemory::new(native, record.mm_id, aliases);
    let caller = Caller::new(record.task, &memory).with_process_fork_allowed(false);
    kernel.exit_mm(&caller).await;
}

fn write_child_tid(pid: libc::pid_t, address: u64, tid: i32) -> io::Result<()> {
    if address == 0 {
        return Err(io::Error::other(
            "WLK requested CLONE_CHILD_SETTID without a native pointer",
        ));
    }
    let bytes = tid.to_ne_bytes();
    let local = libc::iovec {
        iov_base: bytes.as_ptr().cast_mut().cast(),
        iov_len: bytes.len(),
    };
    let remote = libc::iovec {
        iov_base: address as usize as *mut libc::c_void,
        iov_len: bytes.len(),
    };
    // SAFETY: the local bytes live through the call and ptrace stopped the child at its birth event.
    let written = unsafe { libc::process_vm_writev(pid, &local, 1, &remote, 1, 0) };
    if written == bytes.len() as isize {
        Ok(())
    } else if written < 0 {
        Err(io::Error::last_os_error())
    } else {
        Err(io::Error::other(
            "short write while setting native child TID",
        ))
    }
}
