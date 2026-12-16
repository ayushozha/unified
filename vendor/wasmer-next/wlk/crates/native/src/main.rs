#![cfg(target_os = "linux")]

use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::{CString, OsStr},
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use wlk_abi::{Fd, GrndFlags, OpenFlags, S32Ptr, Ulong};
use wlk_host::{BlockingSource, Host, Stdio};
use wlk_kernel::{Dispatch, Kernel, ProcessConfig, SyscallEntry};
use wlk_syscalls::{
    Caller, Control, ExitMm, Fault, GuestAction, Layer, Syscall, UserMemory, UserSlice,
    UserSliceMut,
};
use wlk_vfs::MountFlags;

mod clock;
mod cputime;
mod device;
mod elf;
mod exec;
mod fs;
mod hostfd;
mod hostfs;
mod hostops;
mod hostsock;
mod injection;
mod ioctl;
mod mapping;
mod memory;
mod msg;
mod net;
mod newfd;
mod notify;
mod platform;
mod poll;
mod procfs;
mod runtime;
mod scheduler;
mod signal;
mod sync;
mod sys;
mod twin;
mod volumes;
mod wait;

const MAX_TRANSFER: usize = 16 * 1024 * 1024;
pub(crate) use memory::AliasRegistry;

fn main() {
    if let Err(error) = run_cli() {
        eprintln!("wlk-native: {error}");
        std::process::exit(1);
    }
}

fn run_cli() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut trace = false;
    let mut root = PathBuf::from("/");
    let mut volume_specs = Vec::new();
    let mut host_sockets = Vec::new();
    let mut host_devices = Vec::new();
    let mut program = None;
    let mut guest_args = Vec::new();

    while let Some(arg) = args.next() {
        if program.is_none() && arg == "--trace" {
            trace = true;
        } else if program.is_none() && arg == "--root" {
            root = PathBuf::from(args.next().ok_or_else(usage)?);
        } else if program.is_none() && arg == "--volume" {
            volume_specs.push(volumes::parse(&args.next().ok_or_else(usage)?)?);
        } else if program.is_none() && arg == "--host-socket" {
            host_sockets.push(args.next().ok_or_else(usage)?.as_bytes().to_vec());
        } else if program.is_none() && arg == "--host-device" {
            host_devices.push(PathBuf::from(args.next().ok_or_else(usage)?));
        } else if program.is_none() && arg == "--help" {
            println!("{}", usage());
            return Ok(());
        } else {
            program = Some(PathBuf::from(arg));
            guest_args.extend(args);
            break;
        }
    }

    let program = program.ok_or_else(usage)?;
    elf::validate(&program)?;
    let host_interpreter = elf::interpreter(&std::fs::read(&program)?)?;
    let dynamic_launch = host_interpreter.is_some();
    let program_c = cstring(program.as_os_str())?;
    let mut argv = Vec::with_capacity(guest_args.len() + 1);
    argv.push(program_c.clone());
    argv.extend(
        guest_args
            .iter()
            .map(|arg| cstring(arg.as_os_str()))
            .collect::<io::Result<Vec<_>>>()?,
    );
    let env = std::env::vars_os()
        .map(|(key, value)| {
            let mut pair = key.as_bytes().to_vec();
            pair.push(b'=');
            pair.extend_from_slice(value.as_bytes());
            CString::new(pair).map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "environment contains NUL")
            })
        })
        .collect::<io::Result<Vec<_>>>()?;

    // Static launches keep the original early fork. Dynamic launches need their WLK-resolved
    // interpreter memfd, which is prepared after the virtual filesystem has mounted.
    // Before any thread or tracee exists, so that all of them inherit the blocked set.
    let forwarded = signal::forwarded_signalfd()?;
    let children = signal::child_signalfd()?;
    let mut child = if dynamic_launch {
        None
    } else {
        Some(platform::Child::spawn(&program_c, &argv, &env)?)
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let local = tokio::task::LocalSet::new();
    let fs_root = root.clone();
    device::configure(&host_devices)?;
    hostsock::configure(
        std::fs::canonicalize(&root)?,
        volume_specs.clone(),
        host_sockets,
    );
    let fs_volumes = volume_specs.clone();
    let process_args = argv
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let process_env = env
        .iter()
        .map(|value| value.to_string_lossy().into_owned())
        .collect();
    let (kernel, task) = local.block_on(&runtime, async move {
        let host: Arc<dyn Host> = Arc::new(clock::NativeHost::new());
        // One thread drives every traced task's syscalls (`run_supervisor`).
        let options = wlk_vfs_host::Options {
            offload: true,
            ..Default::default()
        };
        let fs = wlk_vfs_host::open(&fs_root, host.clone(), options)?;
        let network = net::network(host.clone())?;
        // memfd_create's files live on the kernel's internal tmpfs.
        let shm =
            wlk_vfs_mem::MemFs::new(Arc::new(wlk_kernel::HostClock(host.clone())), 0o1777, 0, 0);
        let kernel = Arc::new(
            Kernel::new(host.clone(), fs)
                .with_shm(Arc::new(shm))
                .with_network(network)
                .with_binfmt(Arc::new(exec::NativeBinfmt))
                .with_init(),
        );
        // Resolve process magic links through WLK, not the supervisor's host procfs.
        kernel
            .vfs()
            .mount(
                b"/proc",
                kernel.procfs(),
                MountFlags {
                    nosuid: true,
                    nodev: true,
                    noexec: true,
                    ..MountFlags::default()
                },
                true,
            )
            .await
            .map_err(|error| io::Error::other(format!("could not mount procfs: {error:?}")))?;
        volumes::mount(&kernel, host, &fs_volumes).await?;
        hostfs::mount(&kernel);
        let stdio = host_stdio();
        let task = kernel
            .spawn(ProcessConfig {
                args: process_args,
                env: process_env,
                stdio,
            })
            .map_err(|errno| io::Error::other(format!("WLK process spawn failed: {errno:?}")))?;
        hostsock::record_root(&kernel, task).await;
        Ok::<_, io::Error>((kernel, task))
    })?;

    let mut staged_program = None;
    if dynamic_launch {
        let guest_program =
            exec::guest_path_for_host(&program, &root, &volume_specs)?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "dynamic program must be visible under --root or a --volume mount",
                )
            })?;
        let native_args: Vec<Vec<u8>> = argv.iter().map(|arg| arg.as_bytes().to_vec()).collect();
        let native_env: Vec<Vec<u8>> = env.iter().map(|value| value.as_bytes().to_vec()).collect();
        let prepared = local.block_on(
            &runtime,
            exec::prepare_guest_program(
                &kernel,
                task,
                &guest_program,
                native_args.clone(),
                native_env,
            ),
        )?;
        let (launch_path, launch_argv) = if let (Some(loader), Some(interpreter_path)) =
            (&prepared.interpreter, &prepared.interpreter_path)
        {
            (
                loader.path.clone(),
                exec::loader_argv(loader, interpreter_path, &guest_program, &native_args)?,
            )
        } else {
            (prepared.main.path.clone(), argv.clone())
        };
        // TODO(native): dynamic bootstrap currently forks after WLK runtime startup; the child
        // path uses only async-signal-safe setup calls before execve.
        child = Some(platform::Child::spawn(&launch_path, &launch_argv, &env)?);
        staged_program = Some(prepared);
    }

    let aliases = Arc::new(Mutex::new(AliasRegistry::default()));
    let mut child = child.ok_or_else(|| io::Error::other("native child was not started"))?;
    let root_pid = child.root_pid();
    let mut scheduler = scheduler::Scheduler::default();
    let (vpid, vtid) = local.block_on(&runtime, guest_ids(&kernel, task, root_pid, &aliases))?;
    scheduler.insert_root(root_pid, task, vpid, vtid);
    let cwd = guest_cwd(&root)?;
    local.block_on(
        &runtime,
        set_guest_cwd(&kernel, task, root_pid, aliases.clone(), &cwd),
    )?;

    // ptrace ownership is per thread on Linux: keep run() on the same thread that forked and
    // established TRACEME. LocalSet::block_on drives WLK's async syscall work at each stop.
    let label = program.display().to_string();
    let run_result = local.block_on(
        &runtime,
        runtime::run_supervisor(
            &mut child,
            kernel.clone(),
            &mut scheduler,
            aliases.clone(),
            trace,
            label,
            &forwarded,
            &children,
        ),
    );
    local.block_on(
        &runtime,
        cleanup_kernel_tasks(&kernel, &mut scheduler, aliases),
    );
    drop(staged_program);
    let status = run_result?;
    std::process::exit(status);
}

fn usage() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "usage: wlk-native [--trace] [--root DIR] [--volume HOST:GUEST[:ro]] [--host-socket PATH] [--host-device PATH] PROGRAM [ARGS...]",
    )
}

fn cstring(value: &OsStr) -> io::Result<CString> {
    CString::new(value.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "argument contains NUL"))
}

fn host_stdio() -> Stdio {
    let output = Stdio::from_fns(
        |bytes| {
            use std::io::Write as _;
            // TODO(native): propagate host pipe errors through the WLK stdio sink.
            let _ = io::stdout().lock().write_all(bytes);
        },
        |bytes| {
            use std::io::Write as _;
            // TODO(native): propagate host pipe errors through the WLK stdio sink.
            let _ = io::stderr().lock().write_all(bytes);
        },
    );
    Stdio {
        stdin: Arc::new(BlockingSource::new(io::stdin())),
        stdout: output.stdout,
        stderr: output.stderr,
    }
}

struct DispatchCompletion {
    native: libc::pid_t,
    task: wlk_syscalls::TaskId,
    action: platform::Action,
    /// The call is a `clone` that asks for `CLONE_CHILD_SETTID`.
    child_settid: bool,
    pending: Vec<GuestAction>,
    spawn: Option<scheduler::SpawnApproval>,
    image: Option<exec::NativeImage>,
    exit_call: bool,
}

pub(crate) fn exec_single_threaded(scheduler: &scheduler::Scheduler, mm_id: u64) -> bool {
    // TODO(native): implement Linux de_thread semantics before allowing exec with sibling TIDs.
    scheduler
        .tasks()
        .filter(|(_, record)| record.mm_id == mm_id)
        .count()
        == 1
}

#[allow(clippy::too_many_arguments)]
async fn handle_request(
    kernel: Arc<Kernel>,
    task: wlk_syscalls::TaskId,
    mm_id: u64,
    aliases: Arc<Mutex<AliasRegistry>>,
    request: platform::Request,
    trace: bool,
    program: String,
    synthesized: signal::Synthesized,
) -> io::Result<DispatchCompletion> {
    clock::note_call(request);
    let mut completion = dispatch_request(
        kernel.clone(),
        task,
        mm_id,
        aliases.clone(),
        request,
        trace,
        program,
    )
    .await?;
    if twin::may_open_shm(request)
        && let platform::Action::Return(fd) = completion.action
        && fd >= 0
    {
        let memory = BridgeMemory::new(request.pid, mm_id, aliases.clone());
        twin::adopt_shm(&kernel, task, &memory, wlk_abi::Fd(fd as i32)).await;
    }
    let thread = signal::NativeThread {
        tgid: mm_id as libc::pid_t,
        tid: request.pid,
    };
    let frame = signal::deliver(
        thread,
        &completion.pending,
        completion.exit_call,
        &synthesized,
    );
    completion.action = signal::resolve(completion.action, frame, request);
    clock::settle_sleep(request, completion.action);
    Ok(completion)
}

async fn dispatch_request(
    kernel: Arc<Kernel>,
    task: wlk_syscalls::TaskId,
    mm_id: u64,
    aliases: Arc<Mutex<AliasRegistry>>,
    request: platform::Request,
    trace: bool,
    program: String,
) -> io::Result<DispatchCompletion> {
    if request.nr == libc::SYS_exit_group {
        // A process's exit, from any of its threads, reaches WLK once Linux has torn it down (see
        // [`LeaderExits`]), so a WLK parent's wait never returns while its mappings remain.
        leader_exits().begin(mm_id, request.args[0] as i32 & 0xff);
        if trace {
            eprintln!(
                "[wlk-native] {program}: exit_group({}) -> native first",
                request.args[0] as i32
            );
        }
        return Ok(DispatchCompletion {
            native: request.pid,
            task,
            action: platform::Action::Native,
            child_settid: false,
            pending: take_pending(&kernel, task),
            spawn: None,
            image: None,
            exit_call: false,
        });
    }
    let exec_invocation = exec::native_invocation(request).ok().flatten();
    if request.nr == libc::SYS_execveat {
        let flags = request.args[4] as u32;
        if flags & wlk_abi::AtFlags::AT_EMPTY_PATH.0 != 0
            && exec_invocation
                .as_ref()
                .is_some_and(|invocation| invocation.path.is_empty())
        {
            // TODO(native): resolve dynamic AT_EMPTY_PATH through WLK descriptor identity before
            // supporting it; reject before the WLK exec commit so the old image remains intact.
            return Ok(unsupported_completion(request, task, &program, trace));
        }
        if let Some(invocation) = exec_invocation.as_ref()
            && request.args[0] as i32 != libc::AT_FDCWD
            && !invocation.path.starts_with(b"/")
        {
            let dfd = Fd(request.args[0] as i32);
            let bytes = match exec::read_guest_file_at(&kernel, task, dfd, &invocation.path).await {
                Ok(bytes) => bytes,
                Err(_) => {
                    // TODO(native): resolve the dirfd target through WLK descriptor path metadata
                    // so unreadable static execveat files can retain their existing support.
                    return Ok(unsupported_completion(request, task, &program, trace));
                }
            };
            if matches!(elf::interpreter(&bytes), Ok(Some(_))) {
                // TODO(native): pass the dirfd-resolved guest pathname to explicit ld.so.
                // Returning ENOSYS here avoids committing a dynamic exec whose relative lookup
                // would otherwise lose its dirfd semantics.
                return Ok(unsupported_completion(request, task, &program, trace));
            }
        }
    }
    if signal::is_mirrored(request.nr) {
        let mut memory = BridgeMemory::new(request.pid, mm_id, aliases.clone());
        let action = match signal::mirror(&kernel, task, &mut memory, request).await {
            Ok(()) => platform::Action::Native,
            Err(raw) => platform::Action::Return(raw),
        };
        let caller = Caller::new(task, &memory).with_process_fork_allowed(false);
        kernel.run_task_work(&caller).await;
        if trace {
            eprintln!(
                "[wlk-native] {program}: mirrored signal syscall {} -> {action:?}",
                request.nr
            );
        }
        return Ok(DispatchCompletion {
            native: request.pid,
            task,
            action,
            child_settid: false,
            pending: take_pending(&kernel, task),
            spawn: None,
            image: None,
            exit_call: false,
        });
    }
    if native_startup_allowed(request) {
        return Ok(DispatchCompletion {
            native: request.pid,
            task,
            action: platform::Action::Native,
            child_settid: false,
            pending: Vec::new(),
            spawn: None,
            image: None,
            exit_call: false,
        });
    }

    if request.nr == libc::SYS_mmap
        && let Some(action) =
            mapping::handle_mmap(request, &kernel, task, mm_id, aliases.clone()).await?
    {
        let memory = BridgeMemory::new(request.pid, mm_id, aliases);
        let caller = Caller::new(task, &memory).with_process_fork_allowed(false);
        kernel.run_task_work(&caller).await;
        return Ok(DispatchCompletion {
            native: request.pid,
            task,
            action,
            child_settid: false,
            pending: take_pending(&kernel, task),
            spawn: None,
            image: None,
            exit_call: false,
        });
    }

    let device_memory = BridgeMemory::new(request.pid, mm_id, aliases.clone());
    if let Some(action) = device::handle(request, &kernel, task, &device_memory).await {
        if trace {
            eprintln!(
                "[wlk-native] {program}: host device call {} -> {action:?}",
                request.nr
            );
        }
        return Ok(DispatchCompletion {
            action,
            pending: take_pending(&kernel, task),
            ..return_completion(request, task, 0)
        });
    }
    if let Some(raw) = hostops::handle(request, &kernel, task, mm_id, aliases.clone()).await {
        if trace {
            eprintln!(
                "[wlk-native] {program}: host object call {} -> {raw}{}",
                request.nr,
                hostops::trace_suffix(request.nr)
            );
        }
        // A wait for a host object may have been ended by a signal WLK now delivers.
        let memory = BridgeMemory::new(request.pid, mm_id, aliases.clone());
        let caller = Caller::new(task, &memory).with_process_fork_allowed(false);
        kernel.run_task_work(&caller).await;
        return Ok(DispatchCompletion {
            pending: take_pending(&kernel, task),
            ..return_completion(request, task, raw)
        });
    }
    if let Some(raw) = procfs::open(request, &kernel, task, mm_id, aliases.clone()).await {
        if trace {
            eprintln!(
                "[wlk-native] {program}: native /proc view {} -> {raw}",
                request.nr
            );
        }
        return Ok(return_completion(request, task, raw));
    }
    if let Some(action) = wait::handle(request, &kernel, task, trace, &program).await? {
        let memory = BridgeMemory::new(request.pid, mm_id, aliases);
        let caller = Caller::new(task, &memory).with_process_fork_allowed(false);
        kernel.run_task_work(&caller).await;
        return Ok(DispatchCompletion {
            native: request.pid,
            task,
            action,
            child_settid: false,
            pending: take_pending(&kernel, task),
            spawn: None,
            image: None,
            exit_call: false,
        });
    }

    let mut stat_memory = BridgeMemory::new(request.pid, mm_id, aliases.clone());
    if let Some(action) =
        fs::handle_stat(request, &kernel, task, &mut stat_memory, trace, &program).await?
    {
        let memory = BridgeMemory::new(request.pid, mm_id, aliases.clone());
        let caller = Caller::new(task, &memory).with_process_fork_allowed(false);
        kernel.run_task_work(&caller).await;
        return Ok(DispatchCompletion {
            native: request.pid,
            task,
            action,
            child_settid: false,
            pending: take_pending(&kernel, task),
            spawn: None,
            image: None,
            exit_call: false,
        });
    }

    let mut memory = BridgeMemory::new(request.pid, mm_id, aliases.clone());
    if let Some(suspend) = signal::suspend_call(&kernel, task, &mut memory, request).await {
        match suspend {
            Ok(call) => {
                return dispatch_call(&kernel, task, &memory, call, request, trace, &program).await;
            }
            Err(raw) => return Ok(return_completion(request, task, raw)),
        }
    }
    let mut call = match ioctl::translate(request, &mut memory) {
        Ok(call) => call,
        Err(errno) => {
            let fd = Fd(request.args[0] as i32);
            let raw = match kernel.snapshot_descriptors(task, &[fd]) {
                Ok(set) if set.get(fd).is_some_and(|descriptor| descriptor.present) => errno,
                Ok(_) => -(libc::EBADF as i64),
                Err(error) => -(error.0 as i64),
            };
            return Ok(DispatchCompletion {
                native: request.pid,
                task,
                action: platform::Action::Return(raw),
                child_settid: false,
                pending: Vec::new(),
                spawn: None,
                image: None,
                exit_call: false,
            });
        }
    };
    if call.is_none() {
        match newfd::translate(request, &mut memory, &kernel, task) {
            Some(newfd::Translation::Call(translated)) => call = Some(translated),
            Some(newfd::Translation::Return(raw)) => {
                return Ok(DispatchCompletion {
                    native: request.pid,
                    task,
                    action: platform::Action::Return(raw),
                    child_settid: false,
                    pending: Vec::new(),
                    spawn: None,
                    image: None,
                    exit_call: false,
                });
            }
            None => {}
        }
    }
    if matches!(
        request.nr,
        libc::SYS_poll
            | libc::SYS_ppoll
            | libc::SYS_select
            | libc::SYS_pselect6
            | libc::SYS_epoll_wait
            | libc::SYS_epoll_pwait
            | libc::SYS_epoll_pwait2
    ) {
        // A write the guest just made to a host pipe or socket is seen by its next wait.
        hostfd::registry().settle();
    }
    if call.is_none()
        && let Some(translation) = poll::translate(request, &mut memory)
            .or_else(|| clock::translate(request, &mut memory))
            .or_else(|| sys::translate(request, &mut memory))
            .or_else(|| msg::translate(request, &mut memory))
            .or_else(|| signal::translate(request))
            .or_else(|| sync::translate(request, &mut memory))
    {
        match translation {
            newfd::Translation::Call(translated) => call = Some(translated),
            newfd::Translation::Return(raw) => {
                return Ok(DispatchCompletion {
                    native: request.pid,
                    task,
                    action: platform::Action::Return(raw),
                    child_settid: false,
                    pending: Vec::new(),
                    spawn: None,
                    image: None,
                    exit_call: false,
                });
            }
        }
    }
    if call.is_none() {
        let translated = exec::translate(request, &mut memory).and_then(|call| match call {
            Some(call) => Ok(Some(call)),
            None => fs::translate(request, &mut memory).and_then(|call| match call {
                Some(call) => Ok(Some(call)),
                None => net::translate(request, &mut memory),
            }),
        });
        call = match translated {
            Ok(call) => call,
            Err(_) => {
                return Ok(DispatchCompletion {
                    native: request.pid,
                    task,
                    action: platform::Action::Return(-(libc::EFAULT as i64)),
                    child_settid: false,
                    pending: Vec::new(),
                    spawn: None,
                    image: None,
                    exit_call: false,
                });
            }
        };
    }
    let mut native_args = request.args;
    let mut spawn_kind = None;
    let mut child_settid = false;

    if call.is_none() {
        call = match request.nr {
            0 => {
                let len = bounded_len(request.args[2]);
                let addr = memory.map(request.args[1], len, false, true)?;
                Some(Syscall::Read {
                    fd: Fd(request.args[0] as i32),
                    buf: UserSliceMut::new(addr, len as u32),
                })
            }
            17 => {
                let len = bounded_len(request.args[2]);
                let addr = memory.map(request.args[1], len, false, true)?;
                Some(Syscall::Pread64 {
                    fd: Fd(request.args[0] as i32),
                    buf: UserSliceMut::new(addr, len as u32),
                    pos: request.args[3] as i64,
                })
            }
            18 => {
                let len = bounded_len(request.args[2]);
                let addr = memory.map(request.args[1], len, true, false)?;
                Some(Syscall::Pwrite64 {
                    fd: Fd(request.args[0] as i32),
                    buf: UserSlice::new(addr, len as u32),
                    pos: request.args[3] as i64,
                })
            }
            1 => {
                let len = bounded_len(request.args[2]);
                let addr = memory.map(request.args[1], len, true, false)?;
                Some(Syscall::Write {
                    fd: Fd(request.args[0] as i32),
                    buf: UserSlice::new(addr, len as u32),
                })
            }
            2 | 257 => {
                let path = if request.nr == 2 {
                    request.args[0]
                } else {
                    request.args[1]
                };
                let addr = memory.map(path, 4096, true, false)?;
                Some(Syscall::Openat {
                    dfd: if request.nr == 2 {
                        Fd(libc::AT_FDCWD)
                    } else {
                        Fd(request.args[0] as i32)
                    },
                    filename: wlk_abi::Cstr::new(addr),
                    flags: OpenFlags(if request.nr == 2 {
                        request.args[1] as u32
                    } else {
                        request.args[2] as u32
                    }),
                    mode: if request.nr == 2 {
                        request.args[2] as u32
                    } else {
                        request.args[3] as u32
                    },
                })
            }
            3 => Some(Syscall::Close {
                fd: Fd(request.args[0] as i32),
            }),
            8 => Some(Syscall::Lseek {
                fd: Fd(request.args[0] as i32),
                offset: request.args[1] as i64,
                whence: wlk_abi::SeekWhence(request.args[2] as i32),
            }),
            19 | 20 => {
                let is_read = request.nr == 19;
                let (addr, count) = match map_iovecs(&mut memory, request, is_read)? {
                    Ok(value) => value,
                    Err(errno) => {
                        return Ok(DispatchCompletion {
                            native: request.pid,
                            task,
                            action: platform::Action::Return(errno),
                            child_settid: false,
                            pending: Vec::new(),
                            spawn: None,
                            image: None,
                            exit_call: false,
                        });
                    }
                };
                let vec = wlk_abi::ConstIovecArray::new(addr);
                Some(if is_read {
                    Syscall::Readv {
                        fd: Fd(request.args[0] as i32),
                        vec,
                        vlen: count,
                    }
                } else {
                    Syscall::Writev {
                        fd: Fd(request.args[0] as i32),
                        vec,
                        vlen: count,
                    }
                })
            }
            39 => Some(Syscall::Getpid),
            56..=58 => {
                let (flags, stack, parent_tid, tls, child_tid, thread) = if request.nr == 57 {
                    (libc::SIGCHLD as u64, 0, 0, 0, 0, false)
                } else if request.nr == 58 {
                    (
                        (libc::CLONE_VM | libc::CLONE_VFORK | libc::SIGCHLD) as u64,
                        0,
                        0,
                        0,
                        0,
                        false,
                    )
                } else {
                    let flags = request.args[0];
                    if flags > u64::from(u32::MAX) {
                        // TODO(native): the WLK syscall ABI currently represents clone flags as wasm32.
                        return Ok(unsupported_completion(request, task, &program, trace));
                    }
                    let thread = flags & libc::CLONE_THREAD as u64 != 0;
                    if request.args[1] != 0 && !thread && !is_vfork(flags) {
                        // TODO(native): process fork with a custom child stack needs a native stack handoff.
                        return Ok(unsupported_completion(request, task, &program, trace));
                    }
                    (
                        flags,
                        request.args[1],
                        request.args[2],
                        request.args[4],
                        request.args[3],
                        thread,
                    )
                };
                if thread {
                    let required = libc::CLONE_VM as u64
                        | libc::CLONE_FS as u64
                        | libc::CLONE_FILES as u64
                        | libc::CLONE_SIGHAND as u64
                        | libc::CLONE_THREAD as u64;
                    if flags & required != required {
                        // TODO(native): reject unsupported Linux clone flag combinations explicitly.
                        return Ok(unsupported_completion(request, task, &program, trace));
                    }
                    let parent_tid_guest = if parent_tid == 0 {
                        0
                    } else {
                        memory.map_alias(parent_tid, 4, true, true)?
                    };
                    let child_tid_guest = if child_tid == 0 {
                        0
                    } else {
                        memory.map_alias(child_tid, 4, true, true)?
                    };
                    let tls_guest = if tls == 0 {
                        0
                    } else {
                        memory.map_alias(tls, 16, true, true)?
                    };
                    spawn_kind = Some(scheduler::SpawnKind::Thread);
                    child_settid = flags & libc::CLONE_CHILD_SETTID as u64 != 0;
                    native_args[0] &= !((libc::CLONE_PARENT_SETTID
                        | libc::CLONE_CHILD_SETTID
                        | libc::CLONE_CHILD_CLEARTID)
                        as u64);
                    let (args, start) = thread_spawn_args(
                        &mut memory,
                        flags,
                        parent_tid_guest,
                        child_tid_guest,
                        tls_guest,
                    )?;
                    Some(Syscall::ThreadSpawn {
                        args,
                        args_size: CLONE_ARGS_SIZE,
                        start,
                        start_size: THREAD_START_SIZE,
                    })
                } else {
                    let vfork = is_vfork(flags);
                    if !vfork
                        && (flags & (libc::CLONE_VM | libc::CLONE_VFORK) as u64 != 0 || stack != 0)
                    {
                        // TODO(native): process fork with shared/custom memory is not implemented.
                        return Ok(unsupported_completion(request, task, &program, trace));
                    }
                    // A native vfork keeps CLONE_VM, so Linux shares the memory and keeps the
                    // parent stopped until the child execs or exits. WLK only reaches memory
                    // through the bridge, so it models a fork whose parent waits for vfork-done.
                    let flags = if vfork {
                        flags & !(libc::CLONE_VM as u64)
                    } else {
                        flags
                    };
                    let parent_tid_guest = if parent_tid == 0 {
                        0
                    } else {
                        memory.map_alias(parent_tid, 4, true, true)?
                    };
                    let child_tid_guest = if child_tid == 0 {
                        0
                    } else {
                        memory.map_alias(child_tid, 4, true, true)?
                    };
                    let tls_guest = if tls == 0 {
                        0
                    } else {
                        memory.map_alias(tls, 16, true, true)?
                    };
                    spawn_kind = Some(scheduler::SpawnKind::Process);
                    child_settid = flags & libc::CLONE_CHILD_SETTID as u64 != 0;
                    native_args[0] &= !((libc::CLONE_PARENT_SETTID
                        | libc::CLONE_CHILD_SETTID
                        | libc::CLONE_CHILD_CLEARTID)
                        as u64);
                    Some(Syscall::Clone {
                        clone_flags: flags as Ulong,
                        newsp: 0,
                        parent_tidptr: S32Ptr::new(parent_tid_guest),
                        tls: tls_guest,
                        child_tidptr: S32Ptr::new(child_tid_guest),
                    })
                }
            }
            60 | 231 => Some(if request.nr == 60 {
                Syscall::Exit {
                    error_code: request.args[0] as i32,
                }
            } else {
                Syscall::ExitGroup {
                    error_code: request.args[0] as i32,
                }
            }),
            79 => {
                let len = bounded_len(request.args[1]);
                let addr = memory.map(request.args[0], len, false, true)?;
                Some(Syscall::Getcwd {
                    buf: UserSliceMut::new(addr, len as u32),
                })
            }
            102 => Some(Syscall::Getuid),
            104 => Some(Syscall::Getgid),
            107 => Some(Syscall::Geteuid),
            108 => Some(Syscall::Getegid),
            110 => Some(Syscall::Getppid),
            109 => Some(Syscall::Setpgid {
                pid: request.args[0] as i32,
                pgid: request.args[1] as i32,
            }),
            111 => Some(Syscall::Getpgid { pid: 0 }),
            112 => Some(Syscall::Setsid),
            121 => Some(Syscall::Getpgid {
                pid: request.args[0] as i32,
            }),
            124 => Some(Syscall::Getsid {
                pid: request.args[0] as i32,
            }),
            186 => Some(Syscall::Gettid),
            318 => {
                let len = bounded_len(request.args[1]);
                let addr = memory.map(request.args[0], len, false, true)?;
                Some(Syscall::Getrandom {
                    ubuf: UserSliceMut::new(addr, len as u32),
                    flags: GrndFlags(request.args[2] as u32),
                })
            }
            _ => None,
        };
    }

    let Some(call) = call else {
        return Ok(unsupported_completion(request, task, &program, trace));
    };
    let process_fork = spawn_kind == Some(scheduler::SpawnKind::Process);
    let caller = Caller::new(task, &memory).with_process_fork_allowed(process_fork);
    let result = SyscallEntry(Dispatch).call(&caller, call, &kernel).await;
    let raw = match result {
        Ok(value) => value.to_raw(),
        Err(error) => signal::error_raw(&error),
    };
    let raw = memory.finish(raw);
    let closes = std::mem::take(&mut *memory.closes.borrow_mut());
    for fd in closes {
        let _ = SyscallEntry(Dispatch)
            .call(&caller, Syscall::Close { fd: Fd(fd) }, &kernel)
            .await;
    }
    kernel.run_task_work(&caller).await;
    let pending = take_pending(&kernel, task);
    let mut spawn = None;
    let mut image = None;
    for action in &pending {
        match *action {
            GuestAction::Fork {
                child, pid, tid, ..
            } if spawn_kind == Some(scheduler::SpawnKind::Process) => {
                let mut approval = scheduler::Scheduler::approval_from_request(
                    scheduler::SpawnKind::Process,
                    child,
                    pid,
                    tid,
                    native_args,
                    mm_id,
                );
                if matches!(request.nr, libc::SYS_fork | libc::SYS_vfork) {
                    // platform.rs rewrites these to clone, whose arguments clobber registers
                    // the guest expects the syscall to preserve.
                    approval.restore_args = Some(request.args);
                }
                spawn = Some(approval);
            }
            GuestAction::StartThread {
                task: child, tid, ..
            } if spawn_kind == Some(scheduler::SpawnKind::Thread) => {
                spawn = Some(scheduler::Scheduler::approval_from_request(
                    scheduler::SpawnKind::Thread,
                    child,
                    tid,
                    tid,
                    native_args,
                    mm_id,
                ));
            }
            GuestAction::Exec { .. } => {
                let wlk_image = kernel
                    .take_image(task)
                    .ok_or_else(|| io::Error::other("WLK exec action has no image"))?;
                image = Some(
                    exec::prepare_exec_image(&kernel, task, &wlk_image, exec_invocation.as_ref())
                        .await?,
                );
                aliases
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clear_mm(mm_id);
            }
            _ => {}
        }
    }
    if trace {
        eprintln!("[wlk-native] {program}: {call:?} -> {raw}");
    }
    let exit_call = raw >= 0 && matches!(call, Syscall::Exit { .. } | Syscall::ExitGroup { .. });
    let action = if let Some(approval) = spawn {
        platform::Action::NativeSyscall(approval.native_args)
    } else if exit_call && raw >= 0 {
        platform::Action::Native
    } else {
        platform::Action::Return(raw)
    };
    Ok(DispatchCompletion {
        native: request.pid,
        task,
        action,
        child_settid,
        pending,
        spawn,
        image,
        exit_call,
    })
}

/// The size of the `clone_args` and `thread-start` records [`thread_spawn_args`] passes.
const CLONE_ARGS_SIZE: u32 = 88;
const THREAD_START_SIZE: u32 = 8;

/// WLK's `thread-spawn` takes `clone3`'s arguments and a `thread-start` record, which a native
/// `clone` of a thread has neither of: both go into supervisor-local scratch memory. The native
/// thread goes on running on its own native stack, so the stack WLK is told of only meets
/// `thread-spawn`'s checks: the kernel just hands it on to the execution layer, which this
/// runner is. A thread has no exit signal, as `clone` ignores it for one, and `clone` ignores
/// `CLONE_DETACHED` (musl's `pthread_create` passes it), which `clone3` refuses.
fn thread_spawn_args(
    memory: &mut BridgeMemory,
    flags: u64,
    parent_tid: u32,
    child_tid: u32,
    tls: u32,
) -> io::Result<(wlk_abi::ConstCloneArgsPtr, wlk_abi::ConstThreadStartPtr)> {
    const STACK: u64 = 0x10;
    let mut args = vec![0u8; CLONE_ARGS_SIZE as usize];
    let fields = [
        (0, flags & !((libc::CSIGNAL | libc::CLONE_DETACHED) as u64)),
        (16, u64::from(child_tid)),
        (24, u64::from(parent_tid)),
        (40, STACK),
        (48, STACK),
        (56, u64::from(tls)),
    ];
    for (at, value) in fields {
        args[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    let args = memory.map_local(args)?;
    let start = memory.map_local(vec![0; THREAD_START_SIZE as usize])?;
    Ok((wlk_abi::GuestPtr::new(args), wlk_abi::GuestPtr::new(start)))
}

/// `vfork` and `clone(CLONE_VM | CLONE_VFORK)` without `CLONE_THREAD`, as glibc and musl
/// `posix_spawn` use.
fn is_vfork(flags: u64) -> bool {
    let vfork = (libc::CLONE_VM | libc::CLONE_VFORK) as u64;
    flags & vfork == vfork && flags & libc::CLONE_THREAD as u64 == 0
}

fn return_completion(
    request: platform::Request,
    task: wlk_syscalls::TaskId,
    raw: i64,
) -> DispatchCompletion {
    DispatchCompletion {
        native: request.pid,
        task,
        action: platform::Action::Return(raw),
        child_settid: false,
        pending: Vec::new(),
        spawn: None,
        image: None,
        exit_call: false,
    }
}

/// Dispatch one translated call whose result needs no further native conversion.
async fn dispatch_call(
    kernel: &Kernel,
    task: wlk_syscalls::TaskId,
    memory: &BridgeMemory,
    call: Syscall,
    request: platform::Request,
    trace: bool,
    program: &str,
) -> io::Result<DispatchCompletion> {
    let caller = Caller::new(task, memory).with_process_fork_allowed(false);
    let raw = match SyscallEntry(Dispatch).call(&caller, call, kernel).await {
        Ok(value) => value.to_raw(),
        Err(error) => signal::error_raw(&error),
    };
    kernel.run_task_work(&caller).await;
    if trace {
        eprintln!("[wlk-native] {program}: {call:?} -> {raw}");
    }
    Ok(DispatchCompletion {
        pending: take_pending(kernel, task),
        child_settid: false,
        ..return_completion(request, task, raw)
    })
}

fn unsupported_completion(
    request: platform::Request,
    task: wlk_syscalls::TaskId,
    program: &str,
    trace: bool,
) -> DispatchCompletion {
    if trace {
        eprintln!(
            "[wlk-native] {program}: unsupported native syscall {} args={:#x?} -> -ENOSYS",
            request.nr, request.args
        );
    }
    DispatchCompletion {
        native: request.pid,
        task,
        action: platform::Action::Return(-(libc::ENOSYS as i64)),
        child_settid: false,
        pending: Vec::new(),
        spawn: None,
        image: None,
        exit_call: false,
    }
}

fn take_pending(kernel: &Kernel, task: wlk_syscalls::TaskId) -> Vec<GuestAction> {
    let mut actions = Vec::new();
    while let Some(action) = kernel.take_pending(task) {
        actions.push(action);
    }
    actions
}

/// Processes one of whose threads called `exit_group`, by native thread group, with the code.
///
/// WLK's `exit_group` makes the process a zombie as soon as the leader leaves its memory,
/// which would let a WLK parent's `wait` return before Linux tears down the native mappings
/// (a parent sealing a memfd its child mapped writable then fails with `EBUSY`). So the call
/// runs natively first, and the threads' WLK exits, with the recorded code, run once Linux
/// reports every thread of the group gone.
#[derive(Default)]
pub(crate) struct LeaderExits(Mutex<HashMap<u64, i32>>);

impl LeaderExits {
    fn begin(&self, mm_id: u64, code: i32) {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(mm_id, code);
    }

    /// The exit code the leader of `mm_id` called `exit_group` with, if it did.
    pub(crate) fn code(&self, mm_id: u64) -> Option<i32> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&mm_id)
            .copied()
    }

    pub(crate) fn finish(&self, mm_id: u64) -> Option<i32> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&mm_id)
    }
}

pub(crate) fn leader_exits() -> &'static LeaderExits {
    static EXITS: std::sync::OnceLock<LeaderExits> = std::sync::OnceLock::new();
    EXITS.get_or_init(LeaderExits::default)
}

/// How a native task ended without a WLK exit call.
#[derive(Clone, Copy, Debug)]
pub(crate) enum NativeExit {
    Code(i32),
    /// Killed by this signal. WLK takes the same fatal signal, so a waiting guest parent sees
    /// a signal death rather than an exit status.
    Signal(i32),
}

impl NativeExit {
    pub(crate) fn from_wait_status(status: i32) -> Self {
        match status & 0x7f {
            0 => Self::Code((status >> 8) & 0xff),
            signal => Self::Signal(signal),
        }
    }
}

async fn cleanup_kernel_task(
    kernel: &Kernel,
    native: libc::pid_t,
    record: scheduler::TaskRecord,
    aliases: Arc<Mutex<AliasRegistry>>,
    status: NativeExit,
) {
    let memory = BridgeMemory::new(native, record.mm_id, aliases.clone());
    let caller = Caller::new(record.task, &memory).with_process_fork_allowed(false);
    if !record.exit_seen {
        let killed = match status {
            NativeExit::Signal(signal) => {
                signal::mirror_death(kernel, record.task, native, record, aliases.clone(), signal)
                    .await
            }
            NativeExit::Code(_) => false,
        };
        if !killed {
            let error_code = match status {
                NativeExit::Code(code) => code,
                NativeExit::Signal(signal) => 128 + signal,
            };
            let _ = SyscallEntry(Dispatch)
                .call(&caller, Syscall::ExitGroup { error_code }, kernel)
                .await;
        }
    }
    kernel.run_task_work(&caller).await;
    for action in take_pending(kernel, record.task) {
        match action {
            GuestAction::ExitMm { task } if task == record.task => {}
            GuestAction::Exit(_) => {}
            _ => {
                // TODO(native): route any non-exit action emitted during teardown before releasing the task.
            }
        }
    }
    // ExitMm is centralized here so a pending ExitMm action cannot cause duplicate release.
    kernel.exit_mm(&caller).await;
    kernel.release(record.task);
}

async fn cleanup_kernel_tasks(
    kernel: &Kernel,
    scheduler: &mut scheduler::Scheduler,
    aliases: Arc<Mutex<AliasRegistry>>,
) {
    let remaining = scheduler.tasks().collect::<Vec<_>>();
    for (native, record) in remaining {
        cleanup_kernel_task(kernel, native, record, aliases.clone(), NativeExit::Code(1)).await;
        scheduler.remove(native);
    }
}

fn native_startup_allowed(request: platform::Request) -> bool {
    let arg = request.args;
    match request.nr {
        // TODO(native): this explicit native startup allowlist is temporary; add native mm/TLS ABI handling.
        // Native anonymous mappings, heap setup and protection changes used by static libc.
        9 => arg[3] as i32 & libc::MAP_ANONYMOUS != 0,
        10 | 11 | 12 | 28 => true, // mprotect, munmap, brk, madvise
        // msync writes back the caller's own shared file mappings (host objects and twins).
        26 => true,
        // mincore and membarrier only inspect or order the native address space.
        // TODO(native): the native robust list is walked by Linux at thread exit, so its futex
        // wakes do not reach WLK waiters.
        27 | 273 | 324 => true,
        25 => arg[3] as i32 & !(libc::MREMAP_MAYMOVE | libc::MREMAP_FIXED) == 0,
        // TLS and process startup bookkeeping.
        // rt_sigaction, rt_sigprocmask and rt_sigreturn also run natively, after signal.rs
        // mirrors them.
        131 | 334 => true,
        158 => matches!(arg[0] as i32, 0x1001..=0x1004), // ARCH_*_FS/GS
        // Naming an anonymous native mapping (PR_SET_VMA, PR_SET_VMA_ANON_NAME).
        157 => arg[0] == 0x5356_4d41 && arg[1] == 0,
        // Runtime limit queries only; do not let the tracee raise its host limits.
        // The caller's own memory limits, queried or set, are the native process's; the other
        // limits are WLK's (sys.rs), which enforces them.
        302 => {
            arg[0] as i32 == 0
                && matches!(
                    arg[1] as u32,
                    libc::RLIMIT_DATA
                        | libc::RLIMIT_STACK
                        | libc::RLIMIT_RSS
                        | libc::RLIMIT_MEMLOCK
                        | libc::RLIMIT_AS
                )
        }
        _ => false,
    }
}

fn bounded_len(requested: u64) -> usize {
    // TODO(native): return a short successful count for transfers beyond this scratch limit.
    requested.min(MAX_TRANSFER as u64).min(u32::MAX as u64) as usize
}

fn guest_cwd(root: &Path) -> io::Result<Vec<u8>> {
    let root = std::fs::canonicalize(root)?;
    let cwd = std::env::current_dir()?;
    let relative = cwd.strip_prefix(&root).unwrap_or_else(|_| Path::new(""));
    let guest = if relative.as_os_str().is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", relative.display())
    };
    Ok(guest.into_bytes())
}

async fn set_guest_cwd(
    kernel: &Kernel,
    task: wlk_syscalls::TaskId,
    pid: libc::pid_t,
    aliases: Arc<Mutex<AliasRegistry>>,
    path: &[u8],
) -> io::Result<()> {
    let mut bytes = path.to_vec();
    bytes.push(0);
    bytes.resize((bytes.len() + 255) & !255, 0);
    let mut memory = BridgeMemory::new(pid, pid as u64, aliases);
    let addr = memory.map_local(bytes)?;
    let caller = Caller::new(task, &memory).with_process_fork_allowed(false);
    match SyscallEntry(Dispatch)
        .call(
            &caller,
            Syscall::Chdir {
                filename: wlk_abi::Cstr::new(addr),
            },
            kernel,
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(wlk_syscalls::SysErr::Errno(errno)) => {
            Err(io::Error::other(format!("WLK chdir failed: {errno:?}")))
        }
        Err(_) => Err(io::Error::other("WLK chdir failed")),
    }
}

/// The root task's guest-visible process and thread IDs, which signal targets name.
async fn guest_ids(
    kernel: &Kernel,
    task: wlk_syscalls::TaskId,
    pid: libc::pid_t,
    aliases: &Arc<Mutex<AliasRegistry>>,
) -> io::Result<(i32, i32)> {
    let memory = BridgeMemory::new(pid, pid as u64, aliases.clone());
    let caller = Caller::new(task, &memory).with_process_fork_allowed(false);
    let mut ids = [0; 2];
    for (id, call) in ids.iter_mut().zip([Syscall::Getpid, Syscall::Gettid]) {
        *id = match SyscallEntry(Dispatch).call(&caller, call, kernel).await {
            Ok(value) => value.to_raw() as i32,
            Err(_) => return Err(io::Error::other("WLK could not report the root task IDs")),
        };
    }
    Ok((ids[0], ids[1]))
}

fn map_iovecs(
    memory: &mut BridgeMemory,
    request: platform::Request,
    writable: bool,
) -> io::Result<Result<(u32, u32), i64>> {
    if request.args[2] > 1024 {
        return Ok(Err(-(libc::EINVAL as i64)));
    }
    let count = request.args[2] as usize;
    Ok(
        msg::map_iovec_table(memory, request.pid, request.args[1], count, writable)?
            .map(|table| (table, count as u32)),
    )
}

pub(crate) fn read_remote(pid: libc::pid_t, address: u64, bytes: &mut [u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let local = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: bytes.len(),
    };
    let remote = libc::iovec {
        iov_base: address as usize as *mut libc::c_void,
        iov_len: bytes.len(),
    };
    // SAFETY: the local slice is valid and the remote pointer is copied by the kernel from
    // the stopped tracee rather than dereferenced in this process.
    unsafe { libc::process_vm_readv(pid, &local, 1, &remote, 1, 0) == bytes.len() as isize }
}

pub(crate) fn write_remote(pid: libc::pid_t, address: u64, bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    let local = libc::iovec {
        iov_base: bytes.as_ptr().cast_mut().cast(),
        iov_len: bytes.len(),
    };
    let remote = libc::iovec {
        iov_base: address as usize as *mut libc::c_void,
        iov_len: bytes.len(),
    };
    // SAFETY: the local slice is valid and process_vm_writev copies into the stopped tracee
    // without dereferencing the remote pointer in this process.
    unsafe { libc::process_vm_writev(pid, &local, 1, &remote, 1, 0) == bytes.len() as isize }
}

struct Region {
    guest: u32,
    host: u64,
    len: usize,
    read: bool,
    write: bool,
    local: Option<RefCell<Vec<u8>>>,
}

/// Runs after a successful WLK dispatch to convert a local scratch result to its native layout.
/// It receives the raw result and returns the result the tracee sees.
type Fixup = Box<dyn FnOnce(&BridgeMemory, i64) -> i64>;

pub(crate) struct BridgeMemory {
    pid: libc::pid_t,
    mm_id: u64,
    aliases: Arc<Mutex<AliasRegistry>>,
    regions: Vec<Region>,
    next: u32,
    next_local: u32,
    fixups: RefCell<Vec<Fixup>>,
    /// WLK descriptors a fixup found the guest must not keep, closed after the call.
    closes: RefCell<Vec<i32>>,
}

impl BridgeMemory {
    pub(crate) fn new(pid: libc::pid_t, mm_id: u64, aliases: Arc<Mutex<AliasRegistry>>) -> Self {
        Self {
            pid,
            mm_id,
            aliases,
            regions: Vec::new(),
            next: memory::transient_base(),
            next_local: memory::local_scratch_base(),
            fixups: RefCell::new(Vec::new()),
            closes: RefCell::new(Vec::new()),
        }
    }

    pub(crate) fn pid(&self) -> libc::pid_t {
        self.pid
    }

    pub(crate) fn aliases(&self) -> Arc<Mutex<AliasRegistry>> {
        self.aliases.clone()
    }

    /// The native thread group, whose ID also names the address space.
    pub(crate) fn tgid(&self) -> libc::pid_t {
        self.mm_id as libc::pid_t
    }

    pub(crate) fn map(
        &mut self,
        host: u64,
        len: usize,
        read: bool,
        write: bool,
    ) -> io::Result<u32> {
        let aligned = self
            .next
            .checked_add(255)
            .ok_or_else(|| io::Error::other("scratch address overflow"))?
            & !255;
        let span = len
            .max(256)
            .checked_add(256)
            .ok_or_else(|| io::Error::other("scratch length overflow"))?;
        self.next = aligned
            .checked_add(
                u32::try_from(span).map_err(|_| io::Error::other("scratch range too large"))?,
            )
            .ok_or_else(|| io::Error::other("scratch range overflow"))?;
        self.regions.push(Region {
            guest: aligned,
            host,
            len,
            read,
            write,
            local: None,
        });
        Ok(aligned)
    }

    pub(crate) fn map_alias(
        &mut self,
        host: u64,
        len: usize,
        read: bool,
        write: bool,
    ) -> io::Result<u32> {
        let guest = self
            .aliases
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .alias(self.mm_id, host)?;
        self.regions.push(Region {
            guest,
            host,
            len,
            read,
            write,
            local: None,
        });
        Ok(guest)
    }

    pub(crate) fn map_local(&mut self, bytes: Vec<u8>) -> io::Result<u32> {
        self.map_scratch(bytes, false)
    }

    /// Map supervisor-local bytes that WLK reads and, when `writable`, writes. Read the result
    /// back with [`Self::scratch`], typically from a fixup registered with [`Self::after`].
    pub(crate) fn map_scratch(&mut self, bytes: Vec<u8>, writable: bool) -> io::Result<u32> {
        let len = bytes.len();
        let aligned = self
            .next_local
            .checked_add(255)
            .ok_or_else(|| io::Error::other("scratch address overflow"))?
            & !255;
        let span = len
            .max(256)
            .checked_add(256)
            .ok_or_else(|| io::Error::other("scratch length overflow"))?;
        self.next_local = aligned
            .checked_add(
                u32::try_from(span).map_err(|_| io::Error::other("scratch range too large"))?,
            )
            .ok_or_else(|| io::Error::other("scratch range overflow"))?;
        self.regions.push(Region {
            guest: aligned,
            host: 0,
            len,
            read: true,
            write: writable,
            local: Some(RefCell::new(bytes)),
        });
        Ok(aligned)
    }

    /// The current contents of the local scratch region that starts at `addr`.
    pub(crate) fn scratch(&self, addr: u32) -> Vec<u8> {
        self.regions
            .iter()
            .find(|region| region.guest == addr)
            .and_then(|region| region.local.as_ref())
            .map(|local| local.borrow().clone())
            .unwrap_or_default()
    }

    pub(crate) fn close_later(&self, fd: i32) {
        self.closes.borrow_mut().push(fd);
    }

    pub(crate) fn after(&self, fixup: impl FnOnce(&BridgeMemory, i64) -> i64 + 'static) {
        self.fixups.borrow_mut().push(Box::new(fixup));
    }

    /// Apply the registered fixups to a WLK result. They run only for successful results.
    pub(crate) fn finish(&self, raw: i64) -> i64 {
        let fixups = std::mem::take(&mut *self.fixups.borrow_mut());
        if raw < 0 {
            return raw;
        }
        fixups.into_iter().fold(
            raw,
            |raw, fixup| {
                if raw < 0 { raw } else { fixup(self, raw) }
            },
        )
    }

    fn transfer(&self, addr: u32, bytes: &mut [u8], write: bool) -> Result<(), Fault> {
        if bytes.is_empty() {
            return Ok(());
        }
        let region = self.regions.iter().find(|region| {
            let end = u64::from(region.guest) + region.len as u64;
            u64::from(addr) >= u64::from(region.guest)
                && u64::from(addr) + bytes.len() as u64 <= end
        });
        let remote_addr = if let Some(region) = region {
            if (write && !region.write) || (!write && !region.read) {
                return Err(Fault);
            }
            let offset = u64::from(addr - region.guest);
            if let Some(local) = &region.local {
                let start = offset as usize;
                if write {
                    local
                        .borrow_mut()
                        .get_mut(start..start + bytes.len())
                        .ok_or(Fault)?
                        .copy_from_slice(bytes);
                } else {
                    bytes.copy_from_slice(
                        local
                            .borrow()
                            .get(start..start + bytes.len())
                            .ok_or(Fault)?,
                    );
                }
                return Ok(());
            }
            region.host.checked_add(offset).ok_or(Fault)?
        } else {
            // TODO(native): retained sync-word aliases outlive a syscall's transient region list.
            self.aliases
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .resolve(self.mm_id, addr, bytes.len())
                .ok_or(Fault)?
        };
        if remote_addr == 0 {
            return Err(Fault);
        }
        // SAFETY: local points at a live Rust slice; the remote pointer is an address in the
        // stopped tracee, and process_vm_* copies without dereferencing it in this process.
        let local = libc::iovec {
            iov_base: bytes.as_mut_ptr().cast(),
            iov_len: bytes.len(),
        };
        let remote = libc::iovec {
            iov_base: remote_addr as usize as *mut libc::c_void,
            iov_len: bytes.len(),
        };
        let copied = unsafe {
            if write {
                libc::process_vm_writev(self.pid, &local, 1, &remote, 1, 0)
            } else {
                libc::process_vm_readv(self.pid, &local, 1, &remote, 1, 0)
            }
        };
        (copied == bytes.len() as isize).then_some(()).ok_or(Fault)
    }
}

impl UserMemory for BridgeMemory {
    fn read<'a>(
        &'a self,
        addr: u32,
        buf: &'a mut [u8],
    ) -> wlk_syscalls::LocalFuture<'a, Result<(), Fault>> {
        Box::pin(async move { self.transfer(addr, buf, false) })
    }

    fn write<'a>(
        &'a self,
        addr: u32,
        data: &'a [u8],
    ) -> wlk_syscalls::LocalFuture<'a, Result<(), Fault>> {
        Box::pin(async move {
            let mut copy = data.to_vec();
            self.transfer(addr, &mut copy, true)
        })
    }

    fn size(&self) -> wlk_syscalls::LocalFuture<'_, u64> {
        Box::pin(async { u32::MAX as u64 })
    }
    fn grow(&self, _pages: u32) -> wlk_syscalls::LocalFuture<'_, Option<u64>> {
        Box::pin(async { None })
    }

    fn can_duplicate(&self) -> wlk_syscalls::LocalFuture<'_, bool> {
        // TODO(native): Linux fork provides the real copy-on-write address space; WLK only sees
        // its bookkeeping task, while NativeMemory continues to proxy each host TID's memory.
        Box::pin(async { true })
    }
}
