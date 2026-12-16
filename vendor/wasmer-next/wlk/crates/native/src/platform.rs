//! Synchronous Linux x86_64 seccomp and ptrace events. All ptrace calls stay on the
//! thread that forked the tracee; the async scheduler polls this interface from that thread.

use std::{
    collections::HashSet,
    ffi::{CStr, CString},
    io, mem, ptr,
};

#[derive(Clone, Copy, Debug)]
pub struct Request {
    pub pid: libc::pid_t,
    pub nr: i64,
    pub args: [u64; 6],
    /// The stack pointer at the syscall.
    pub sp: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Native,
    /// Execute the native syscall and report its syscall-exit stop to the scheduler.
    NativeSyscall([u64; 6]),
    Return(i64),
    Signal(i32),
    /// Skip the syscall and run it again from its instruction, after any signal handler:
    /// Linux's restart of an interrupted call.
    Restart,
    /// Run this native syscall instead of the one the task made.
    Replace(i64, [u64; 6]),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BirthKind {
    Fork,
    Vfork,
    Clone,
}

#[derive(Clone, Copy, Debug)]
pub enum Event {
    Seccomp(Request),
    Birth {
        parent: libc::pid_t,
        child: libc::pid_t,
        kind: BirthKind,
    },
    SyscallExit {
        pid: libc::pid_t,
        result: i64,
    },
    Exec {
        pid: libc::pid_t,
    },
    ExitStop {
        pid: libc::pid_t,
        wait_status: i32,
    },
    SignalStop {
        pid: libc::pid_t,
        signal: i32,
    },
    NewbornStop {
        pid: libc::pid_t,
    },
    Gone {
        pid: libc::pid_t,
        status: i32,
    },
}

pub struct Child {
    pid: libc::pid_t,
    tids: HashSet<libc::pid_t>,
    active: bool,
    exec_seen: bool,
    initial_exec_attempted: bool,
    /// When the tracees were last waited for one by one ([`Self::poll_event`]).
    last_scan: std::time::Instant,
    /// Stops the wildcard wait did not report but a wait for the tracee did.
    missed: u64,
    trace: bool,
}

/// How often the tracees are waited for one by one when the wildcard wait reports nothing.
const SCAN_INTERVAL: std::time::Duration = std::time::Duration::from_millis(20);

const PR_SET_NO_NEW_PRIVS: libc::c_int = 38;
const PR_SET_SECCOMP: libc::c_int = 22;
const SECCOMP_MODE_FILTER: libc::c_ulong = 2;
const SECCOMP_SET_MODE_FILTER: libc::c_ulong = 1;
const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
pub(crate) const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
const SECCOMP_RET_TRACE: u32 = 0x7ff0_0000;
const SECCOMP_RET_ALLOW: u32 = 0x7fff_0000;
const AUDIT_ARCH_X86_64: u32 = 0xc000_003e;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;
const PTRACE_O_TRACEFORK: usize = 0x0000_0002;
const PTRACE_O_TRACEVFORK: usize = 0x0000_0004;
const PTRACE_O_TRACECLONE: usize = 0x0000_0008;
const PTRACE_O_TRACEEXEC: usize = 0x0000_0010;
const PTRACE_O_EXITKILL: usize = 0x0010_0000;
const PTRACE_O_TRACESECCOMP: usize = 0x0000_0080;
const PTRACE_O_TRACEEXIT: usize = 0x0000_0040;
const PTRACE_O_TRACESYSGOOD: usize = 0x0000_0001;
const PTRACE_EVENT_FORK: u32 = 1;
const PTRACE_EVENT_VFORK: u32 = 2;
const PTRACE_EVENT_CLONE: u32 = 3;
const PTRACE_EVENT_EXEC: u32 = 4;
const PTRACE_EVENT_EXIT: u32 = 6;
const PTRACE_EVENT_SECCOMP: u32 = 7;
const WAIT_ALL: libc::c_int = 0x4000_0000; // __WALL

impl Child {
    pub fn spawn(program: &CStr, argv: &[CString], env: &[CString]) -> io::Result<Self> {
        let mut argv_ptrs: Vec<*const libc::c_char> = argv.iter().map(|arg| arg.as_ptr()).collect();
        argv_ptrs.push(ptr::null());
        let mut env_ptrs: Vec<*const libc::c_char> = env.iter().map(|item| item.as_ptr()).collect();
        env_ptrs.push(ptr::null());
        let mut filter = syscall_filter(crate::notify::cookie());
        // SAFETY: sigemptyset initialises the set it is given.
        let mut unblocked: libc::sigset_t = unsafe { mem::zeroed() };
        unsafe { libc::sigemptyset(&mut unblocked) };
        // SAFETY: the forked child uses only prebuilt buffers and async-signal-safe syscalls before
        // execve. Static launches fork before Tokio starts; dynamic launches fork after runtime
        // startup, so keep this branch free of allocation, locks, and non-signal-safe Rust code.
        // TODO(native): replace the post-runtime dynamic fork with a pre-runtime launch handshake.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(io::Error::last_os_error());
        }
        if pid == 0 {
            unsafe {
                // Terminal signals go to the supervisor only, which forwards them through WLK
                // (the guest never touches the terminal natively), and the guest starts with
                // none of the supervisor's blocked signals.
                if libc::setpgid(0, 0) == -1
                    || libc::sigprocmask(libc::SIG_SETMASK, &unblocked, ptr::null_mut()) == -1
                {
                    libc::_exit(126);
                }
                // The tracee's native descriptor table holds the twins of host devices at
                // their WLK descriptors' numbers (device.rs), which may be high; the guest's
                // own limit is WLK's.
                let mut nofile: libc::rlimit = std::mem::zeroed();
                if libc::getrlimit(libc::RLIMIT_NOFILE, &mut nofile) == 0 {
                    nofile.rlim_cur = nofile.rlim_max;
                    libc::setrlimit(libc::RLIMIT_NOFILE, &nofile);
                }
                if libc::ptrace(
                    libc::PTRACE_TRACEME,
                    0,
                    ptr::null_mut::<libc::c_void>(),
                    ptr::null_mut::<libc::c_void>(),
                ) == -1
                {
                    libc::_exit(126);
                }
                if libc::kill(libc::getpid(), libc::SIGSTOP) == -1 {
                    libc::_exit(126);
                }
                if libc::prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == -1 {
                    libc::_exit(126);
                }
                let mut filter_program = libc::sock_fprog {
                    len: filter.len() as u16,
                    filter: filter.as_mut_ptr(),
                };
                // With a notification listener for installing host descriptors (notify.rs)
                // where the kernel has them.
                let listening = libc::syscall(
                    libc::SYS_seccomp,
                    SECCOMP_SET_MODE_FILTER,
                    crate::notify::SECCOMP_FILTER_FLAG_NEW_LISTENER,
                    &mut filter_program as *mut libc::sock_fprog,
                ) >= 0;
                if !listening
                    && libc::prctl(
                        PR_SET_SECCOMP,
                        SECCOMP_MODE_FILTER,
                        &mut filter_program as *mut libc::sock_fprog as libc::c_ulong,
                    ) == -1
                {
                    libc::_exit(126);
                }
                libc::execve(program.as_ptr(), argv_ptrs.as_ptr(), env_ptrs.as_ptr());
                libc::_exit(127);
            }
        }

        let mut status = 0;
        if let Err(err) = waitpid(pid, &mut status) {
            kill_and_reap(pid);
            return Err(err);
        }
        if !libc::WIFSTOPPED(status) || libc::WSTOPSIG(status) != libc::SIGSTOP {
            kill_and_reap(pid);
            return Err(io::Error::other(format!(
                "child {pid} missed its initial SIGSTOP"
            )));
        }
        let mut child = Self {
            pid,
            tids: HashSet::from([pid]),
            active: true,
            exec_seen: false,
            initial_exec_attempted: false,
            last_scan: std::time::Instant::now(),
            missed: 0,
            trace: false,
        };
        child.set_options(pid)?;
        Ok(child)
    }

    pub fn root_pid(&self) -> libc::pid_t {
        self.pid
    }

    /// Log the stops [`Self::poll_event`]'s per-tracee wait catches.
    pub fn set_trace(&mut self, trace: bool) {
        self.trace = trace;
    }

    /// How many stops the wildcard wait missed and the per-tracee wait caught.
    pub fn missed_stops(&self) -> u64 {
        self.missed
    }

    /// A stop the wildcard `waitpid(-1)` did not report, from waiting for each tracee in turn.
    // TODO(native): under headless Chromium, waitpid(-1, __WALL | WNOHANG) has been seen to
    // return 0 while waitpid(tid, ...) of a stopped tracee returned its seccomp stop; this
    // catches such stops and counts them (docs/architecture/native-runner.md, "Missed wait
    // events").
    fn scan(&mut self) -> Option<(libc::pid_t, libc::c_int)> {
        if self.last_scan.elapsed() < SCAN_INTERVAL {
            return None;
        }
        self.last_scan = std::time::Instant::now();
        let mut tids: Vec<libc::pid_t> = self.tids.iter().copied().collect();
        tids.sort_unstable();
        for tid in tids {
            let mut status = 0;
            // SAFETY: waitpid writes the status of the given tracee to a live pointer.
            if unsafe { libc::waitpid(tid, &mut status, WAIT_ALL | libc::WNOHANG) } == tid {
                self.missed += 1;
                if self.trace {
                    eprintln!(
                        "[wlk-native] wait for tracee {tid} caught a stop the wildcard wait missed \
                         (status {status:#x}, {} so far)",
                        self.missed
                    );
                }
                return Some((tid, status));
            }
        }
        None
    }

    pub fn poll_event(&mut self) -> io::Result<Option<Event>> {
        loop {
            let mut status = 0;
            let mut tid = unsafe { libc::waitpid(-1, &mut status, WAIT_ALL | libc::WNOHANG) };
            if tid == 0 {
                match self.scan() {
                    Some((caught, caught_status)) => {
                        tid = caught;
                        status = caught_status;
                    }
                    None => return Ok(None),
                }
            }
            if tid < 0 {
                let error = io::Error::last_os_error();
                if error.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                if error.raw_os_error() == Some(libc::ECHILD) {
                    self.active = false;
                    return Ok(None);
                }
                return Err(error);
            }
            if libc::WIFEXITED(status) {
                self.tids.remove(&tid);
                if self.tids.is_empty() {
                    self.active = false;
                }
                return Ok(Some(Event::Gone {
                    pid: tid,
                    status: libc::WEXITSTATUS(status),
                }));
            }
            if libc::WIFSIGNALED(status) {
                self.tids.remove(&tid);
                if self.tids.is_empty() {
                    self.active = false;
                }
                return Ok(Some(Event::Gone {
                    pid: tid,
                    status: 128 + libc::WTERMSIG(status),
                }));
            }
            if !libc::WIFSTOPPED(status) {
                continue;
            }

            let signal = libc::WSTOPSIG(status);
            let event = (status as u32) >> 16;
            if signal == libc::SIGTRAP && event == PTRACE_EVENT_EXEC {
                self.exec_seen = true;
                return Ok(Some(Event::Exec { pid: tid }));
            }
            if signal == libc::SIGTRAP && event == PTRACE_EVENT_SECCOMP {
                let regs = get_regs(tid)?;
                let nr = regs.orig_rax as i64;
                let is_exit = nr == libc::SYS_exit || nr == libc::SYS_exit_group;
                if !self.exec_seen && nr == libc::SYS_execve {
                    self.initial_exec_attempted = true;
                    crate::notify::adopt_listener(tid);
                    self.resume(tid, Action::Native)?;
                    continue;
                }
                if !self.exec_seen && self.initial_exec_attempted && is_exit {
                    self.resume(tid, Action::Native)?;
                    continue;
                }
                return Ok(Some(Event::Seccomp(Request {
                    pid: tid,
                    nr,
                    args: [regs.rdi, regs.rsi, regs.rdx, regs.r10, regs.r8, regs.r9],
                    sp: regs.rsp,
                })));
            }
            if signal == libc::SIGTRAP && event == PTRACE_EVENT_FORK {
                let child = event_message(tid)? as libc::pid_t;
                self.tids.insert(child);
                return Ok(Some(Event::Birth {
                    parent: tid,
                    child,
                    kind: BirthKind::Fork,
                }));
            }
            if signal == libc::SIGTRAP && event == PTRACE_EVENT_VFORK {
                let child = event_message(tid)? as libc::pid_t;
                self.tids.insert(child);
                return Ok(Some(Event::Birth {
                    parent: tid,
                    child,
                    kind: BirthKind::Vfork,
                }));
            }
            if signal == libc::SIGTRAP && event == PTRACE_EVENT_CLONE {
                let child = event_message(tid)? as libc::pid_t;
                self.tids.insert(child);
                return Ok(Some(Event::Birth {
                    parent: tid,
                    child,
                    kind: BirthKind::Clone,
                }));
            }
            if signal == libc::SIGTRAP && event == PTRACE_EVENT_EXIT {
                return Ok(Some(Event::ExitStop {
                    pid: tid,
                    wait_status: event_message(tid)? as i32,
                }));
            }
            if event == 128 || (tid != self.pid && signal == libc::SIGSTOP) {
                return Ok(Some(Event::NewbornStop { pid: tid }));
            }
            if signal == (libc::SIGTRAP | 0x80) {
                let regs = get_regs(tid)?;
                return Ok(Some(Event::SyscallExit {
                    pid: tid,
                    result: regs.rax as i64,
                }));
            }
            return Ok(Some(Event::SignalStop { pid: tid, signal }));
        }
    }

    /// Resume a stopped task. A task killed meanwhile (a sibling's `exit_group`, `SIGKILL`) is
    /// not an error: waitpid reports its exit next.
    pub fn resume(&mut self, pid: libc::pid_t, action: Action) -> io::Result<()> {
        unless_gone(self.resume_stopped(pid, action))
    }

    fn resume_stopped(&mut self, pid: libc::pid_t, action: Action) -> io::Result<()> {
        match action {
            Action::Native => ptrace_checked(libc::PTRACE_CONT, pid, 0, 0),
            Action::Signal(signal) => ptrace_checked(libc::PTRACE_CONT, pid, 0, signal as usize),
            Action::Return(value) => {
                let mut regs = get_regs(pid)?;
                set_result_and_continue(pid, &mut regs, value)
            }
            Action::Restart => {
                let mut regs = get_regs(pid)?;
                let nr = regs.orig_rax;
                regs.rip -= 2;
                set_result_and_continue(pid, &mut regs, nr as i64)
            }
            Action::Replace(nr, args) => {
                let mut regs = get_regs(pid)?;
                regs.orig_rax = nr as u64;
                Self::write_args(&mut regs, args);
                set_regs(pid, &mut regs)?;
                ptrace_checked(libc::PTRACE_CONT, pid, 0, 0)
            }
            Action::NativeSyscall(args) => {
                let mut regs = get_regs(pid)?;
                let mut args = args;
                if regs.orig_rax == libc::SYS_fork as u64 || regs.orig_rax == libc::SYS_vfork as u64
                {
                    // TODO(native): replace this host-parent workaround while preserving reaping;
                    // CLONE_PARENT currently lets the supervisor reap WLK's virtual children.
                    let vfork = if regs.orig_rax == libc::SYS_vfork as u64 {
                        libc::CLONE_VM | libc::CLONE_VFORK
                    } else {
                        0
                    };
                    regs.orig_rax = libc::SYS_clone as u64;
                    args = [
                        (libc::SIGCHLD | libc::CLONE_PARENT | vfork) as u64,
                        0,
                        0,
                        0,
                        0,
                        0,
                    ];
                } else if regs.orig_rax == libc::SYS_clone as u64
                    && args[0] & libc::CLONE_THREAD as u64 == 0
                    && (args[0] & libc::CLONE_VM as u64 == 0
                        || args[0] & libc::CLONE_VFORK as u64 != 0)
                {
                    // Process clones use the same reaping workaround; WLK keeps guest parentage.
                    args[0] |= libc::CLONE_PARENT as u64;
                }
                [
                    &mut regs.rdi,
                    &mut regs.rsi,
                    &mut regs.rdx,
                    &mut regs.r10,
                    &mut regs.r8,
                    &mut regs.r9,
                ]
                .into_iter()
                .zip(args)
                .for_each(|(register, value)| *register = value);
                set_regs(pid, &mut regs)?;
                ptrace_checked(libc::PTRACE_SYSCALL, pid, 0, 0)
            }
        }
    }

    /// Put back the six syscall argument registers of a stopped task.
    pub fn restore_args(&mut self, pid: libc::pid_t, args: [u64; 6]) -> io::Result<()> {
        unless_gone(Self::set_args(pid, args))
    }

    fn set_args(pid: libc::pid_t, args: [u64; 6]) -> io::Result<()> {
        let mut regs = get_regs(pid)?;
        Self::write_args(&mut regs, args);
        set_regs(pid, &mut regs)
    }

    fn write_args(regs: &mut libc::user_regs_struct, args: [u64; 6]) {
        [
            &mut regs.rdi,
            &mut regs.rsi,
            &mut regs.rdx,
            &mut regs.r10,
            &mut regs.r8,
            &mut regs.r9,
        ]
        .into_iter()
        .zip(args)
        .for_each(|(register, value)| *register = value);
    }

    pub fn set_syscall_result(&mut self, pid: libc::pid_t, value: i64) -> io::Result<()> {
        unless_gone((|| {
            let mut regs = get_regs(pid)?;
            regs.rax = value as u64;
            set_regs(pid, &mut regs)?;
            ptrace_checked(libc::PTRACE_CONT, pid, 0, 0)
        })())
    }

    pub fn exec_image(&mut self, pid: libc::pid_t, path: &CStr) -> io::Result<()> {
        self.exec_image_with_argv(pid, path, None)
    }

    pub fn exec_image_with_argv(
        &mut self,
        pid: libc::pid_t,
        path: &CStr,
        replacement_argv: Option<&[CString]>,
    ) -> io::Result<()> {
        // WLK has committed the image; runtime.rs monitors this handoff and terminates the
        // native task if host exec fails rather than resuming code from the previous image.
        let mut regs = get_regs(pid)?;
        let (mut argv, envp) = if regs.orig_rax == libc::SYS_execveat as u64 {
            (regs.rdx, regs.r10)
        } else {
            (regs.rsi, regs.rdx)
        };
        // TODO(native): reserve a dedicated tracee scratch mapping instead of borrowing stack space.
        let mut bytes = path.to_bytes_with_nul().to_vec();
        let path_offset = 0usize;
        let argv_offset = if let Some(args) = replacement_argv {
            let mut string_offsets = Vec::with_capacity(args.len());
            for argument in args {
                string_offsets.push(bytes.len());
                bytes.extend_from_slice(argument.as_bytes_with_nul());
            }
            let aligned = bytes
                .len()
                .checked_add(7)
                .ok_or_else(|| io::Error::other("native exec argument layout overflows"))?
                & !7;
            bytes.resize(aligned, 0);
            let argv_offset = aligned;
            for offset in string_offsets {
                // The base address is computed below; reserve one pointer slot per argument.
                bytes.extend_from_slice(&(offset as u64).to_le_bytes());
            }
            bytes.extend_from_slice(&0u64.to_le_bytes());
            Some(argv_offset)
        } else {
            None
        };
        let remote = regs
            .rsp
            .checked_sub(bytes.len() as u64 + 256)
            .map(|address| address & !7)
            .ok_or_else(|| io::Error::other("tracee stack address underflow"))?;
        if let (Some(argv_offset), Some(args)) = (argv_offset, replacement_argv) {
            argv = remote + argv_offset as u64;
            for index in 0..args.len() {
                let stored_offset = u64::from_le_bytes(
                    bytes[argv_offset + index * 8..argv_offset + (index + 1) * 8]
                        .try_into()
                        .expect("reserved exec argv pointer"),
                );
                bytes[argv_offset + index * 8..argv_offset + (index + 1) * 8]
                    .copy_from_slice(&(remote + stored_offset).to_le_bytes());
            }
        }
        let local = libc::iovec {
            iov_base: bytes.as_ptr().cast_mut().cast(),
            iov_len: bytes.len(),
        };
        let remote_iov = libc::iovec {
            iov_base: remote as usize as *mut libc::c_void,
            iov_len: bytes.len(),
        };
        // SAFETY: the local strings and pointer table stay alive through the copy.
        let written = unsafe { libc::process_vm_writev(pid, &local, 1, &remote_iov, 1, 0) };
        if written != bytes.len() as isize {
            return Err(io::Error::last_os_error());
        }
        regs.orig_rax = libc::SYS_execve as u64;
        regs.rdi = remote + path_offset as u64;
        regs.rsi = argv;
        regs.rdx = envp;
        set_regs(pid, &mut regs)
    }

    pub fn continue_exit(&mut self, pid: libc::pid_t) -> io::Result<()> {
        unless_gone(ptrace_checked(libc::PTRACE_CONT, pid, 0, 0))
    }

    pub fn continue_syscall(&mut self, pid: libc::pid_t) -> io::Result<()> {
        unless_gone(ptrace_checked(libc::PTRACE_SYSCALL, pid, 0, 0))
    }

    pub fn is_done(&self) -> bool {
        !self.active
    }

    fn set_options(&mut self, tid: libc::pid_t) -> io::Result<()> {
        let options = PTRACE_O_TRACESECCOMP
            | PTRACE_O_TRACEEXEC
            | PTRACE_O_EXITKILL
            | PTRACE_O_TRACESYSGOOD
            | PTRACE_O_TRACEFORK
            | PTRACE_O_TRACEVFORK
            | PTRACE_O_TRACECLONE
            | PTRACE_O_TRACEEXIT;
        ptrace_checked(libc::PTRACE_SETOPTIONS, tid, 0, options)
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if self.active {
            for tid in self.tids.iter().copied() {
                unsafe { libc::kill(tid, libc::SIGKILL) };
            }
            while !self.tids.is_empty() {
                let mut status = 0;
                let tid = unsafe { libc::waitpid(-1, &mut status, WAIT_ALL) };
                if tid < 0 {
                    if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                        continue;
                    }
                    break;
                }
                if libc::WIFEXITED(status) || libc::WIFSIGNALED(status) {
                    self.tids.remove(&tid);
                } else if libc::WIFSTOPPED(status) {
                    let _ = ptrace_checked(libc::PTRACE_CONT, tid, 0, libc::SIGKILL as usize);
                }
            }
        }
    }
}

/// `ESRCH` from ptrace on a task that was stopped means it has been killed since.
fn unless_gone(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.raw_os_error() == Some(libc::ESRCH) => Ok(()),
        result => result,
    }
}

/// The tracee's seccomp program: other ABIs are killed, x32 numbers fail with `ENOSYS`, the
/// native allowlist runs without a ptrace stop, and everything else stops for the supervisor.
/// The allowlist's argument checks are those of `main.rs`'s `native_startup_allowed`, which
/// still judges calls the filter traces.
fn syscall_filter(cookie: u64) -> Vec<libc::sock_filter> {
    const LD_ABS: u16 = 0x20; // BPF_LD | BPF_W | BPF_ABS
    const JEQ: u16 = 0x15; // BPF_JMP | BPF_JEQ | BPF_K
    const JGE: u16 = 0x35;
    const JGT: u16 = 0x25;
    const JSET: u16 = 0x45;
    const RET: u16 = 0x06;
    const ALLOW: u32 = SECCOMP_RET_ALLOW;
    // seccomp_data: nr at 0, arch at 4, then six 64-bit arguments from 16, low word first.
    let low = |arg: u32| 16 + arg * 8;
    let mut filter = vec![
        instruction(LD_ABS, 0, 0, 4),
        instruction(JEQ, 1, 0, AUDIT_ARCH_X86_64),
        instruction(RET, 0, 0, SECCOMP_RET_KILL_PROCESS),
        instruction(LD_ABS, 0, 0, 0),
        instruction(JSET, 0, 1, X32_SYSCALL_BIT),
        instruction(RET, 0, 0, SECCOMP_RET_ERRNO | libc::ENOSYS as u32),
    ];
    filter.extend(crate::notify::marker_rule(cookie));
    // Plain allowlisted calls: mprotect, munmap, brk, madvise, msync, mincore,
    // set_robust_list, membarrier, sigaltstack, rseq.
    for nr in [10, 11, 12, 28, 26, 27, 273, 324, 131, 334] {
        filter.push(instruction(JEQ, 0, 1, nr));
        filter.push(instruction(RET, 0, 0, ALLOW));
    }
    // Each block below runs only for its syscall and ends by returning, so the syscall number
    // stays in the accumulator for the blocks after a skipped one.
    let mut block = |nr: u32, body: Vec<libc::sock_filter>| {
        filter.push(instruction(JEQ, 0, body.len() as u8, nr));
        filter.extend(body);
    };
    // mmap: anonymous mappings only.
    block(
        9,
        vec![
            instruction(LD_ABS, 0, 0, low(3)),
            instruction(JSET, 0, 1, libc::MAP_ANONYMOUS as u32),
            instruction(RET, 0, 0, ALLOW),
            instruction(RET, 0, 0, SECCOMP_RET_TRACE),
        ],
    );
    // mremap: no flags but MREMAP_MAYMOVE and MREMAP_FIXED.
    block(
        25,
        vec![
            instruction(LD_ABS, 0, 0, low(3)),
            instruction(
                JSET,
                1,
                0,
                !((libc::MREMAP_MAYMOVE | libc::MREMAP_FIXED) as u32),
            ),
            instruction(RET, 0, 0, ALLOW),
            instruction(RET, 0, 0, SECCOMP_RET_TRACE),
        ],
    );
    // arch_prctl: ARCH_SET_GS, ARCH_SET_FS, ARCH_GET_FS, ARCH_GET_GS.
    block(
        158,
        vec![
            instruction(LD_ABS, 0, 0, low(0)),
            instruction(JGE, 0, 2, 0x1001),
            instruction(JGT, 1, 0, 0x1004),
            instruction(RET, 0, 0, ALLOW),
            instruction(RET, 0, 0, SECCOMP_RET_TRACE),
        ],
    );
    // prlimit64: the caller's own memory limits (RLIMIT_DATA, RLIMIT_STACK, RLIMIT_RSS,
    // RLIMIT_MEMLOCK, RLIMIT_AS), queried or set, which Linux enforces on the native process.
    block(
        302,
        vec![
            instruction(LD_ABS, 0, 0, low(0)),
            instruction(JEQ, 0, 7, 0),
            instruction(LD_ABS, 0, 0, low(1)),
            instruction(JEQ, 4, 0, libc::RLIMIT_DATA),
            instruction(JEQ, 3, 0, libc::RLIMIT_STACK),
            instruction(JEQ, 2, 0, libc::RLIMIT_RSS),
            instruction(JEQ, 1, 0, libc::RLIMIT_MEMLOCK),
            instruction(JEQ, 0, 1, libc::RLIMIT_AS),
            instruction(RET, 0, 0, ALLOW),
            instruction(RET, 0, 0, SECCOMP_RET_TRACE),
        ],
    );
    filter.push(instruction(RET, 0, 0, SECCOMP_RET_TRACE));
    filter
}

const fn instruction(code: u16, jt: u8, jf: u8, k: u32) -> libc::sock_filter {
    libc::sock_filter { code, jt, jf, k }
}

fn waitpid(pid: libc::pid_t, status: &mut libc::c_int) -> io::Result<()> {
    loop {
        let result = unsafe { libc::waitpid(pid, status, 0) };
        if result == pid {
            return Ok(());
        }
        if result == -1 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
    }
}

fn kill_and_reap(pid: libc::pid_t) {
    unsafe { libc::kill(pid, libc::SIGKILL) };
    let mut status = 0;
    let _ = waitpid(pid, &mut status);
}

fn event_message(pid: libc::pid_t) -> io::Result<usize> {
    let mut message = 0usize;
    ptrace_checked(
        libc::PTRACE_GETEVENTMSG,
        pid,
        0,
        &mut message as *mut usize as usize,
    )?;
    Ok(message)
}

fn get_regs(pid: libc::pid_t) -> io::Result<libc::user_regs_struct> {
    let mut regs: libc::user_regs_struct = unsafe { mem::zeroed() };
    ptrace_checked(
        libc::PTRACE_GETREGS,
        pid,
        0,
        &mut regs as *mut libc::user_regs_struct as usize,
    )?;
    Ok(regs)
}

fn set_regs(pid: libc::pid_t, regs: &mut libc::user_regs_struct) -> io::Result<()> {
    ptrace_checked(
        libc::PTRACE_SETREGS,
        pid,
        0,
        regs as *mut libc::user_regs_struct as usize,
    )
}

fn set_result_and_continue(
    pid: libc::pid_t,
    regs: &mut libc::user_regs_struct,
    value: i64,
) -> io::Result<()> {
    regs.orig_rax = u64::MAX;
    regs.rax = value as u64;
    set_regs(pid, regs)?;
    ptrace_checked(libc::PTRACE_CONT, pid, 0, 0)
}

fn ptrace_checked(
    request: libc::c_uint,
    pid: libc::pid_t,
    addr: usize,
    data: usize,
) -> io::Result<()> {
    let result = unsafe {
        libc::ptrace(
            request,
            pid,
            addr as *mut libc::c_void,
            data as *mut libc::c_void,
        )
    };
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run the filter on a `seccomp_data` for `nr` and `args`, as the kernel's BPF does for
    /// the instructions the filter uses.
    fn verdict(nr: u32, args: [u64; 6]) -> u32 {
        let mut data = [0u8; 64];
        data[0..4].copy_from_slice(&nr.to_le_bytes());
        data[4..8].copy_from_slice(&AUDIT_ARCH_X86_64.to_le_bytes());
        for (index, arg) in args.iter().enumerate() {
            data[16 + index * 8..24 + index * 8].copy_from_slice(&arg.to_le_bytes());
        }
        let filter = syscall_filter(COOKIE);
        let (mut pc, mut acc) = (0usize, 0u32);
        loop {
            let op = filter[pc];
            pc += 1;
            let jump = |taken: bool| if taken { op.jt } else { op.jf } as usize;
            match op.code {
                0x20 => {
                    let at = op.k as usize;
                    acc = u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
                }
                0x15 => pc += jump(acc == op.k),
                0x35 => pc += jump(acc >= op.k),
                0x25 => pc += jump(acc > op.k),
                0x45 => pc += jump(acc & op.k != 0),
                0x06 => return op.k,
                code => panic!("unexpected BPF opcode {code:#x}"),
            }
        }
    }

    const COOKIE: u64 = 0x0123_4567_89ab_cdef;

    #[test]
    fn only_the_marker_with_the_cookie_raises_a_notification() {
        let marker = crate::notify::MARKER;
        let notif = crate::notify::SECCOMP_RET_USER_NOTIF;
        let enosys = SECCOMP_RET_ERRNO | libc::ENOSYS as u32;
        assert_eq!(verdict(marker, [COOKIE, 0, 0, 0, 0, 0]), notif);
        assert_eq!(verdict(marker, [COOKIE ^ 1, 0, 0, 0, 0, 0]), enosys);
        assert_eq!(verdict(marker, [COOKIE ^ (1 << 40), 0, 0, 0, 0, 0]), enosys);
        assert_eq!(verdict(marker, [0; 6]), enosys);
        assert_eq!(verdict(16, [3, COOKIE, 0, 0, 0, 0]), SECCOMP_RET_TRACE);
    }

    #[test]
    fn the_filter_allows_only_the_native_allowlist() {
        let anon = (libc::MAP_PRIVATE | libc::MAP_ANONYMOUS) as u64;
        assert_eq!(
            verdict(9, [0, 4096, 3, anon, u64::MAX, 0]),
            SECCOMP_RET_ALLOW
        );
        assert_eq!(
            verdict(9, [0, 4096, 1, libc::MAP_SHARED as u64, 3, 0]),
            SECCOMP_RET_TRACE
        );
        assert_eq!(verdict(10, [0; 6]), SECCOMP_RET_ALLOW);
        assert_eq!(verdict(334, [0; 6]), SECCOMP_RET_ALLOW);
        let maymove = libc::MREMAP_MAYMOVE as u64;
        assert_eq!(verdict(25, [0, 0, 0, maymove, 0, 0]), SECCOMP_RET_ALLOW);
        let dontunmap = 4;
        assert_eq!(verdict(25, [0, 0, 0, dontunmap, 0, 0]), SECCOMP_RET_TRACE);
        assert_eq!(verdict(26, [0x7000, 4096, 4, 0, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(verdict(158, [0x1002, 0, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(verdict(158, [0x1005, 0, 0, 0, 0, 0]), SECCOMP_RET_TRACE);
        assert_eq!(verdict(158, [0x1000, 0, 0, 0, 0, 0]), SECCOMP_RET_TRACE);
        assert_eq!(verdict(302, [0, 3, 0, 0x7000, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(verdict(302, [0, 9, 0, 0x7000, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(
            verdict(302, [0, 7, 0, 0x7000, 0, 0]),
            SECCOMP_RET_TRACE,
            "RLIMIT_NOFILE is WLK's"
        );
        assert_eq!(
            verdict(302, [0, 3, 0x7000, 0, 0, 0]),
            SECCOMP_RET_ALLOW,
            "sets a memory limit"
        );
        assert_eq!(
            verdict(302, [0, 7, 0x7000, 0, 0, 0]),
            SECCOMP_RET_TRACE,
            "sets RLIMIT_NOFILE"
        );
        assert_eq!(
            verdict(302, [42, 3, 0, 0x7000, 0, 0]),
            SECCOMP_RET_TRACE,
            "another pid"
        );
        for traced in [0, 1, 13, 14, 15, 56, 57, 59, 202, 257] {
            assert_eq!(
                verdict(traced, [0; 6]),
                SECCOMP_RET_TRACE,
                "syscall {traced}"
            );
        }
        assert_eq!(
            verdict(X32_SYSCALL_BIT | 1, [0; 6]),
            SECCOMP_RET_ERRNO | libc::ENOSYS as u32
        );
    }
}
