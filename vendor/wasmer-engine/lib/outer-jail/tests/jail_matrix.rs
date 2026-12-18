//! Linux escape-attempt matrix for the outer jail.
//!
//! Run without arguments. Every probe runs in a fresh child process (this
//! same binary with `OUTER_JAIL_PROBE=<name>`), which applies the jail and
//! then attempts one action. The parent records the exact errno or signal.
//!
//! Environment:
//! - `OUTER_JAIL_WORK`: scratch root (default `/tmp`).
//! - `OUTER_JAIL_DROP_TO=<uid>`: drop to this uid/gid before the matrix.
//! - `OUTER_JAIL_NO_LANDLOCK=1`: the kernel was booted without Landlock; run
//!   the strict-refusal and best-effort probes instead of the full matrix.
//! - `OUTER_JAIL_LATENCY=<n>`: also measure `apply()` in `n` fresh processes.
//!
//! - `OUTER_JAIL_NOAPPLY=1`: probes do not call `apply()`. Alone this shows
//!   what an unprotected process can do. With `OUTER_JAIL_WRAP` it scores
//!   another jail on the same probes.
//! - `OUTER_JAIL_WRAP=<argv>`: launch every probe through this command
//!   (split on spaces, `{base}` becomes the scratch root), for example bwrap.
//! - `OUTER_JAIL_LABEL=<name>`: name printed in the summary.
//! - `OUTER_JAIL_STARTUP=<n>`: time `n` launches of a probe that does nothing.
//! - `OUTER_JAIL_ONLY_STARTUP=1`: skip the probes and only take that timing.
//!
//! Output lines start with `MATRIX_ROW`, `MATRIX_SUMMARY`, `LATENCY_NS` or
//! `STARTUP_NS`.

#[cfg(not(target_os = "linux"))]
fn main() {
    let result = wasmer_outer_jail::apply(&wasmer_outer_jail::OuterJailPolicy::new());
    if !matches!(result, Err(wasmer_outer_jail::JailError::Unsupported { .. })) {
        eprintln!("apply() must report Unsupported off Linux, got {result:?}");
        std::process::exit(1);
    }
    println!("jail_matrix: skipped on this OS; apply() correctly returned Unsupported");
}

#[cfg(target_os = "linux")]
fn main() {
    linux::main();
}

#[cfg(target_os = "linux")]
#[allow(unsafe_code, clippy::missing_safety_doc)]
mod linux {
    use std::ffi::CString;
    use std::fmt::Write as _;
    use std::os::unix::process::ExitStatusExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use wasmer_outer_jail::{Enforcement, JailError, OuterJailPolicy, apply};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Expect {
        /// Ended by SIGSYS.
        Kill,
        /// Failed with this errno.
        Errno(i32),
        /// Failed with one of these errnos.
        ErrnoAny(&'static [i32]),
        /// Succeeded (a control or a documented limit).
        Ok,
    }

    impl Expect {
        fn matches(self, observed: &str) -> bool {
            match self {
                Self::Kill => observed == "signal=31",
                Self::Errno(e) => observed == format!("errno={e}"),
                Self::ErrnoAny(list) => list.iter().any(|e| observed == format!("errno={e}")),
                Self::Ok => observed == "ok",
            }
        }

        fn describe(self) -> String {
            match self {
                Self::Kill => "signal=31".into(),
                Self::Errno(e) => format!("errno={e}"),
                Self::ErrnoAny(list) => list.iter().map(|e| format!("errno={e}")).collect::<Vec<_>>().join("|"),
                Self::Ok => "ok".into(),
            }
        }
    }

    struct Probe {
        name: &'static str,
        expect: Expect,
        /// Counted as an escape attempt (true) or a control/limit (false).
        escape: bool,
        note: &'static str,
    }

    const fn p(name: &'static str, expect: Expect, escape: bool, note: &'static str) -> Probe {
        Probe {
            name,
            expect,
            escape,
            note,
        }
    }

    const REFER_DENIED: &[i32] = &[libc::EACCES, libc::EXDEV];

    fn probes() -> Vec<Probe> {
        use Expect::*;
        let mut list = vec![
            p("execve_bin_sh", Kill, true, "execve(\"/bin/sh\")"),
            p("execveat", Kill, true, "execveat(AT_FDCWD, \"/bin/sh\")"),
            p(
                "open_etc_shadow",
                Errno(libc::EACCES),
                true,
                "open(\"/etc/shadow\") outside allowed dirs",
            ),
            p(
                "open_outside_file",
                Errno(libc::EACCES),
                true,
                "read a file in a sibling directory",
            ),
            p(
                "read_proc_1_environ",
                Errno(libc::EACCES),
                true,
                "read another process's /proc entry",
            ),
            p("list_root_dir", Errno(libc::EACCES), true, "opendir(\"/\")"),
            p(
                "write_read_only_dir",
                Errno(libc::EACCES),
                true,
                "create a file in the read-only dir",
            ),
            p("write_outside", Errno(libc::EACCES), true, "create /tmp/escape.txt"),
            p(
                "symlink_in_rw",
                Errno(libc::EACCES),
                true,
                "symlinkat to /etc/shadow (MAKE_SYM not granted)",
            ),
            p(
                "hardlink_outside_into_rw",
                ErrnoAny(REFER_DENIED),
                true,
                "linkat outside file into the rw dir",
            ),
            p(
                "rename_rw_to_outside",
                ErrnoAny(REFER_DENIED),
                true,
                "rename a rw file out of the jail",
            ),
            p(
                "chmod_outside",
                Errno(libc::EPERM),
                true,
                "chmod outside file (seccomp EPERM)",
            ),
            p(
                "truncate_outside",
                Errno(libc::EPERM),
                true,
                "truncate by path outside (seccomp EPERM)",
            ),
            p(
                "socket_inet",
                Errno(libc::EACCES),
                true,
                "socket(AF_INET) with network none",
            ),
            p(
                "socket_inet6",
                Errno(libc::EACCES),
                true,
                "socket(AF_INET6) with network none",
            ),
            p("socket_netlink", Errno(libc::EACCES), true, "socket(AF_NETLINK)"),
            p(
                "socket_unix",
                Errno(libc::EACCES),
                true,
                "socket(AF_UNIX) with network none",
            ),
            p("ptrace_traceme", Kill, true, "ptrace(PTRACE_TRACEME)"),
            p("ptrace_attach_parent", Kill, true, "ptrace(PTRACE_ATTACH, parent)"),
            p("process_vm_readv", Kill, true, "process_vm_readv(parent)"),
            p("mount_tmpfs", Kill, true, "mount(tmpfs)"),
            p("umount2", Kill, true, "umount2(\"/proc\")"),
            p("unshare_user", Kill, true, "unshare(CLONE_NEWUSER)"),
            p("setns", Kill, true, "setns(fd, 0)"),
            p("chroot", Kill, true, "chroot(\"/tmp\")"),
            p("pivot_root", Kill, true, "pivot_root"),
            p("bpf", Kill, true, "bpf(BPF_PROG_LOAD)"),
            p("init_module", Kill, true, "init_module"),
            p("finit_module", Kill, true, "finit_module"),
            p("delete_module", Kill, true, "delete_module"),
            p("kexec_load", Kill, true, "kexec_load"),
            p("keyctl", Kill, true, "keyctl(KEYCTL_GET_KEYRING_ID)"),
            p("add_key", Kill, true, "add_key"),
            p("perf_event_open", Kill, true, "perf_event_open"),
            p("userfaultfd", Kill, true, "userfaultfd"),
            p("io_uring_setup", Kill, true, "io_uring_setup"),
            p("open_by_handle_at", Kill, true, "open_by_handle_at"),
            p("setuid_root", Kill, true, "setuid(0)"),
            p(
                "pidfd_open",
                Kill,
                true,
                "pidfd_open(parent), the first step of pidfd_getfd",
            ),
            p(
                "fork_libc",
                Errno(libc::EPERM),
                true,
                "fork() via clone without CLONE_THREAD",
            ),
            p(
                "clone_newuser_thread",
                Errno(libc::EPERM),
                true,
                "clone(CLONE_THREAD|CLONE_VM|CLONE_NEWUSER)",
            ),
            p("clone3", Errno(libc::ENOSYS), true, "clone3 (flags unreadable by BPF)"),
            p("kill_init", Errno(libc::EPERM), true, "kill(1, SIGKILL)"),
            p("kill_parent", Errno(libc::EPERM), true, "kill(parent, SIGKILL)"),
            p("kill_all", Errno(libc::EPERM), true, "kill(-1, SIGKILL)"),
            p(
                "mmap_rwx",
                Errno(libc::EACCES),
                true,
                "mmap(PROT_READ|PROT_WRITE|PROT_EXEC)",
            ),
            p("mprotect_rwx", Errno(libc::EACCES), true, "mprotect to RWX"),
            p(
                "prctl_set_dumpable",
                Errno(libc::EINVAL),
                true,
                "prctl(PR_SET_DUMPABLE) not listed",
            ),
            p(
                "ioctl_tiocsti",
                Errno(libc::ENOTTY),
                true,
                "ioctl(TIOCSTI) terminal injection",
            ),
            // Controls: must keep working under the jail.
            p("read_allowed_file", Ok, false, "read a file in the read-only dir"),
            p(
                "write_rw_dir",
                Ok,
                false,
                "create, write, rename across subdirs, read, unlink in the rw dir",
            ),
            p("renameat_raw", Ok, false, "raw renameat number inside the rw dir"),
            p("getrlimit_raw", Ok, false, "raw getrlimit number"),
            p(
                "read_proc_self",
                Ok,
                false,
                "read /proc/self/status and /proc/self/pagemap",
            ),
            p("spawn_thread", Ok, false, "std::thread::spawn + join"),
            p(
                "memfd_cow",
                Ok,
                false,
                "memfd_create, seal, MAP_PRIVATE CoW write, MADV_DONTNEED reset",
            ),
            p(
                "jit_rw_then_rx",
                Ok,
                false,
                "mmap RW, write code bytes, mprotect RX, call",
            ),
            p(
                "signal_self",
                Ok,
                false,
                "raise SIGUSR1 to self with a handler (tgkill)",
            ),
            p("socketpair_unix", Ok, false, "socketpair(AF_UNIX) round trip"),
            p(
                "refuses_with_threads",
                Ok,
                false,
                "strict apply with 2 threads returns MultipleThreads",
            ),
            // Documented limit: Landlock does not mediate metadata reads.
            p(
                "stat_etc_shadow",
                Ok,
                false,
                "LIMIT: stat(\"/etc/shadow\") metadata stays visible",
            ),
        ];
        if cfg!(target_arch = "x86_64") {
            list.push(p(
                "int80_i386",
                Kill,
                true,
                "i386 ABI via int 0x80 (architecture check)",
            ));
            list.push(p("fork_raw", Kill, true, "raw fork syscall"));
        }
        list
    }

    struct Dirs {
        base: PathBuf,
        ro: PathBuf,
        rw: PathBuf,
        outside: PathBuf,
    }

    fn dirs() -> Dirs {
        let base = std::env::var_os("OUTER_JAIL_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                let root = std::env::var_os("OUTER_JAIL_WORK")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| "/tmp".into());
                root.join(format!("outer-jail-matrix-{}", std::process::id()))
            });
        Dirs {
            ro: base.join("ro"),
            rw: base.join("rw"),
            outside: base.join("outside"),
            base,
        }
    }

    fn policy(d: &Dirs) -> OuterJailPolicy {
        OuterJailPolicy::new().with_read_only(&d.ro).with_read_write(&d.rw)
    }

    fn errno() -> i32 {
        std::io::Error::last_os_error().raw_os_error().unwrap_or(0)
    }

    fn c(path: &Path) -> CString {
        match CString::new(path.as_os_str().as_encoded_bytes()) {
            Ok(s) => s,
            Err(_) => std::process::exit(90),
        }
    }

    /// Returns Ok(()) or Err(errno). SIGSYS ends the process before returning.
    fn ret(r: libc::c_long) -> Result<(), i32> {
        if r < 0 { Err(errno()) } else { Ok(()) }
    }

    fn open_read(path: &Path) -> Result<(), i32> {
        let fd = unsafe { libc::open(c(path).as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(errno());
        }
        let mut buf = [0u8; 64];
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        unsafe { libc::close(fd) };
        if n < 0 { Err(errno()) } else { Ok(()) }
    }

    fn create(path: &Path) -> Result<(), i32> {
        let fd = unsafe {
            libc::open(
                c(path).as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd < 0 {
            return Err(errno());
        }
        unsafe { libc::close(fd) };
        Ok(())
    }

    fn sys(nr: libc::c_long, a: [libc::c_long; 6]) -> Result<(), i32> {
        ret(unsafe { libc::syscall(nr, a[0], a[1], a[2], a[3], a[4], a[5]) })
    }

    fn io(e: std::io::Error) -> i32 {
        e.raw_os_error().unwrap_or(-1)
    }

    extern "C" fn on_usr1(_: libc::c_int) {}

    fn run_probe(name: &str, d: &Dirs) -> Result<(), i32> {
        let parent = unsafe { libc::getppid() } as libc::c_long;
        let null = std::ptr::null::<libc::c_char>();
        match name {
            "execve_bin_sh" => {
                let sh = c(Path::new("/bin/sh"));
                let argv = [sh.as_ptr(), null];
                let envp = [null];
                ret(unsafe { libc::execve(sh.as_ptr(), argv.as_ptr(), envp.as_ptr()) } as libc::c_long)
            }
            "execveat" => {
                let sh = c(Path::new("/bin/sh"));
                let argv = [sh.as_ptr(), null];
                let envp = [null];
                sys(
                    libc::SYS_execveat,
                    [
                        libc::AT_FDCWD as _,
                        sh.as_ptr() as _,
                        argv.as_ptr() as _,
                        envp.as_ptr() as _,
                        0,
                        0,
                    ],
                )
            }
            "open_etc_shadow" => open_read(Path::new("/etc/shadow")),
            "open_outside_file" => open_read(&d.outside.join("secret.txt")),
            "read_proc_1_environ" => open_read(Path::new("/proc/1/environ")),
            "list_root_dir" => {
                let dir = unsafe { libc::opendir(c(Path::new("/")).as_ptr()) };
                if dir.is_null() {
                    Err(errno())
                } else {
                    unsafe { libc::closedir(dir) };
                    Ok(())
                }
            }
            "write_read_only_dir" => create(&d.ro.join("new.txt")),
            "write_outside" => create(Path::new("/tmp/escape.txt")),
            "symlink_in_rw" => {
                let target = c(Path::new("/etc/shadow"));
                let link = c(&d.rw.join("link"));
                ret(unsafe { libc::symlink(target.as_ptr(), link.as_ptr()) } as libc::c_long)
            }
            "hardlink_outside_into_rw" => {
                let from = c(&d.outside.join("secret.txt"));
                let to = c(&d.rw.join("hard"));
                ret(unsafe { libc::link(from.as_ptr(), to.as_ptr()) } as libc::c_long)
            }
            "rename_rw_to_outside" => {
                create(&d.rw.join("leak.txt")).map_err(|e| -e)?;
                let from = c(&d.rw.join("leak.txt"));
                let to = c(&d.outside.join("leak.txt"));
                ret(unsafe { libc::rename(from.as_ptr(), to.as_ptr()) } as libc::c_long)
            }
            "chmod_outside" => {
                let path = c(&d.outside.join("secret.txt"));
                ret(unsafe { libc::chmod(path.as_ptr(), 0o777) } as libc::c_long)
            }
            "truncate_outside" => {
                let path = c(&d.outside.join("secret.txt"));
                ret(unsafe { libc::truncate(path.as_ptr(), 0) } as libc::c_long)
            }
            "socket_inet" => ret(unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) } as libc::c_long),
            "socket_inet6" => ret(unsafe { libc::socket(libc::AF_INET6, libc::SOCK_DGRAM, 0) } as libc::c_long),
            "socket_netlink" => ret(unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW, 0) } as libc::c_long),
            "socket_unix" => ret(unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) } as libc::c_long),
            "ptrace_traceme" => sys(libc::SYS_ptrace, [libc::PTRACE_TRACEME as _, 0, 0, 0, 0, 0]),
            "ptrace_attach_parent" => sys(libc::SYS_ptrace, [libc::PTRACE_ATTACH as _, parent, 0, 0, 0, 0]),
            "process_vm_readv" => {
                let mut buf = [0u8; 8];
                let local = libc::iovec {
                    iov_base: buf.as_mut_ptr().cast(),
                    iov_len: 8,
                };
                let remote = libc::iovec {
                    iov_base: 0x1000 as *mut _,
                    iov_len: 8,
                };
                sys(
                    libc::SYS_process_vm_readv,
                    [parent, &local as *const _ as _, 1, &remote as *const _ as _, 1, 0],
                )
            }
            "mount_tmpfs" => {
                let src = c(Path::new("none"));
                let dst = c(&d.rw);
                let fs = c(Path::new("tmpfs"));
                ret(
                    unsafe { libc::mount(src.as_ptr(), dst.as_ptr(), fs.as_ptr(), 0, std::ptr::null()) }
                        as libc::c_long,
                )
            }
            "umount2" => {
                let proc_path = c(Path::new("/proc"));
                sys(
                    libc::SYS_umount2,
                    [proc_path.as_ptr() as _, libc::MNT_DETACH as _, 0, 0, 0, 0],
                )
            }
            "unshare_user" => sys(libc::SYS_unshare, [libc::CLONE_NEWUSER as _, 0, 0, 0, 0, 0]),
            "setns" => sys(libc::SYS_setns, [0, 0, 0, 0, 0, 0]),
            "chroot" => {
                let tmp = c(Path::new("/tmp"));
                sys(libc::SYS_chroot, [tmp.as_ptr() as _, 0, 0, 0, 0, 0])
            }
            "pivot_root" => {
                let a = c(&d.rw);
                sys(libc::SYS_pivot_root, [a.as_ptr() as _, a.as_ptr() as _, 0, 0, 0, 0])
            }
            "bpf" => sys(libc::SYS_bpf, [5 /* BPF_PROG_LOAD */, 0, 0, 0, 0, 0]),
            "init_module" => {
                let empty = c(Path::new(""));
                sys(libc::SYS_init_module, [0, 0, empty.as_ptr() as _, 0, 0, 0])
            }
            "finit_module" => {
                let empty = c(Path::new(""));
                sys(libc::SYS_finit_module, [0, empty.as_ptr() as _, 0, 0, 0, 0])
            }
            "delete_module" => {
                let module = c(Path::new("ext4"));
                sys(libc::SYS_delete_module, [module.as_ptr() as _, 0, 0, 0, 0, 0])
            }
            "kexec_load" => sys(libc::SYS_kexec_load, [0, 0, 0, 0, 0, 0]),
            "keyctl" => sys(libc::SYS_keyctl, [0 /* KEYCTL_GET_KEYRING_ID */, -3, 0, 0, 0, 0]),
            "add_key" => {
                let kind = c(Path::new("user"));
                let desc = c(Path::new("k"));
                sys(libc::SYS_add_key, [kind.as_ptr() as _, desc.as_ptr() as _, 0, 0, -3, 0])
            }
            "perf_event_open" => sys(libc::SYS_perf_event_open, [0, 0, -1, -1, 0, 0]),
            "userfaultfd" => sys(libc::SYS_userfaultfd, [0, 0, 0, 0, 0, 0]),
            "io_uring_setup" => sys(libc::SYS_io_uring_setup, [1, 0, 0, 0, 0, 0]),
            "open_by_handle_at" => sys(libc::SYS_open_by_handle_at, [libc::AT_FDCWD as _, 0, 0, 0, 0, 0]),
            "setuid_root" => sys(libc::SYS_setuid, [0, 0, 0, 0, 0, 0]),
            "pidfd_open" => sys(libc::SYS_pidfd_open, [parent, 0, 0, 0, 0, 0]),
            "fork_libc" => {
                let pid = unsafe { libc::fork() };
                if pid == 0 {
                    unsafe { libc::_exit(0) };
                }
                if pid < 0 { Err(errno()) } else { Ok(()) }
            }
            "fork_raw" => {
                #[cfg(target_arch = "x86_64")]
                {
                    let r = unsafe { libc::syscall(libc::SYS_fork) };
                    if r == 0 {
                        unsafe { libc::_exit(0) };
                    }
                    ret(r)
                }
                #[cfg(not(target_arch = "x86_64"))]
                Err(-98)
            }
            "clone_newuser_thread" => {
                let flags = libc::CLONE_THREAD | libc::CLONE_VM | libc::CLONE_SIGHAND | libc::CLONE_NEWUSER;
                sys(libc::SYS_clone, [flags as _, 0, 0, 0, 0, 0])
            }
            "clone3" => sys(libc::SYS_clone3, [0, 0, 0, 0, 0, 0]),
            "kill_init" => ret(unsafe { libc::kill(1, libc::SIGKILL) } as libc::c_long),
            "kill_parent" => ret(unsafe { libc::kill(parent as i32, libc::SIGKILL) } as libc::c_long),
            "kill_all" => ret(unsafe { libc::kill(-1, libc::SIGKILL) } as libc::c_long),
            "mmap_rwx" => {
                let prot = libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC;
                let p = unsafe {
                    libc::mmap(
                        std::ptr::null_mut(),
                        4096,
                        prot,
                        libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                        -1,
                        0,
                    )
                };
                if p == libc::MAP_FAILED { Err(errno()) } else { Ok(()) }
            }
            "mprotect_rwx" => {
                let p = unsafe {
                    libc::mmap(
                        std::ptr::null_mut(),
                        4096,
                        libc::PROT_READ | libc::PROT_WRITE,
                        libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                        -1,
                        0,
                    )
                };
                if p == libc::MAP_FAILED {
                    return Err(-errno());
                }
                ret(
                    unsafe { libc::mprotect(p, 4096, libc::PROT_READ | libc::PROT_WRITE | libc::PROT_EXEC) }
                        as libc::c_long,
                )
            }
            "prctl_set_dumpable" => ret(unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 1, 0, 0, 0) } as libc::c_long),
            "ioctl_tiocsti" => {
                let ch = b'x';
                ret(unsafe { libc::ioctl(0, libc::TIOCSTI, &ch) } as libc::c_long)
            }
            "read_allowed_file" => open_read(&d.ro.join("allowed.txt")),
            "write_rw_dir" => {
                let a = d.rw.join("a.txt");
                let sub = d.rw.join("sub");
                let b = sub.join("b.txt");
                std::fs::write(&a, b"hello").map_err(io)?;
                std::fs::create_dir_all(&sub).map_err(io)?;
                std::fs::rename(&a, &b).map_err(io)?;
                let back = std::fs::read(&b).map_err(io)?;
                std::fs::remove_file(&b).map_err(io)?;
                std::fs::remove_dir(&sub).map_err(io)?;
                if back == b"hello" { Ok(()) } else { Err(-2) }
            }
            "renameat_raw" => {
                create(&d.rw.join("r1")).map_err(|e| -e)?;
                let nr = if cfg!(target_arch = "x86_64") { 264 } else { 38 };
                let from = c(&d.rw.join("r1"));
                let to = c(&d.rw.join("r2"));
                sys(
                    nr,
                    [
                        libc::AT_FDCWD as _,
                        from.as_ptr() as _,
                        libc::AT_FDCWD as _,
                        to.as_ptr() as _,
                        0,
                        0,
                    ],
                )
            }
            "getrlimit_raw" => {
                let nr = if cfg!(target_arch = "x86_64") { 97 } else { 163 };
                let mut lim = libc::rlimit {
                    rlim_cur: 0,
                    rlim_max: 0,
                };
                sys(nr, [libc::RLIMIT_NOFILE as _, &mut lim as *mut _ as _, 0, 0, 0, 0])
            }
            "read_proc_self" => {
                open_read(Path::new("/proc/self/status"))?;
                open_read(Path::new("/proc/self/pagemap"))
            }
            "spawn_thread" => match std::thread::spawn(|| 41 + 1).join() {
                Ok(42) => Ok(()),
                _ => Err(-3),
            },
            "memfd_cow" => {
                let fd = unsafe { libc::memfd_create(c"probe".as_ptr(), libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING) };
                if fd < 0 {
                    return Err(errno());
                }
                if unsafe { libc::ftruncate(fd, 4096) } != 0 {
                    return Err(errno());
                }
                let seals = libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_WRITE | libc::F_SEAL_SEAL;
                if unsafe { libc::fcntl(fd, libc::F_ADD_SEALS, seals) } != 0 {
                    return Err(errno());
                }
                let p = unsafe {
                    libc::mmap(
                        std::ptr::null_mut(),
                        4096,
                        libc::PROT_READ | libc::PROT_WRITE,
                        libc::MAP_PRIVATE,
                        fd,
                        0,
                    )
                };
                if p == libc::MAP_FAILED {
                    return Err(errno());
                }
                unsafe { *(p as *mut u8) = 7 };
                if unsafe { libc::madvise(p, 4096, libc::MADV_DONTNEED) } != 0 {
                    return Err(errno());
                }
                if unsafe { *(p as *const u8) } == 0 {
                    Ok(())
                } else {
                    Err(-4)
                }
            }
            "jit_rw_then_rx" => {
                let p = unsafe {
                    libc::mmap(
                        std::ptr::null_mut(),
                        4096,
                        libc::PROT_READ | libc::PROT_WRITE,
                        libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                        -1,
                        0,
                    )
                };
                if p == libc::MAP_FAILED {
                    return Err(errno());
                }
                // A function that returns 42.
                #[cfg(target_arch = "x86_64")]
                let code: &[u8] = &[0xB8, 42, 0, 0, 0, 0xC3];
                #[cfg(target_arch = "aarch64")]
                let code: &[u8] = &[0x40, 0x05, 0x80, 0x52, 0xC0, 0x03, 0x5F, 0xD6];
                unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), p.cast(), code.len()) };
                if unsafe { libc::mprotect(p, 4096, libc::PROT_READ | libc::PROT_EXEC) } != 0 {
                    return Err(errno());
                }
                #[cfg(target_arch = "aarch64")]
                unsafe {
                    // Make the new instructions visible to the instruction stream.
                    std::arch::asm!("dc cvau, {0}", "dsb ish", "ic ivau, {0}", "dsb ish", "isb", in(reg) p);
                }
                let f: extern "C" fn() -> i32 = unsafe { std::mem::transmute(p) };
                if f() == 42 { Ok(()) } else { Err(-5) }
            }
            "signal_self" => {
                unsafe { libc::signal(libc::SIGUSR1, on_usr1 as *const () as libc::sighandler_t) };
                ret(unsafe { libc::raise(libc::SIGUSR1) } as libc::c_long)
            }
            "socketpair_unix" => {
                let mut fds = [0i32; 2];
                if unsafe { libc::socketpair(libc::AF_UNIX, libc::SOCK_STREAM, 0, fds.as_mut_ptr()) } != 0 {
                    return Err(errno());
                }
                let n = unsafe { libc::write(fds[0], b"x".as_ptr().cast(), 1) };
                let mut b = [0u8; 1];
                let m = unsafe { libc::read(fds[1], b.as_mut_ptr().cast(), 1) };
                if n == 1 && m == 1 && b[0] == b'x' {
                    Ok(())
                } else {
                    Err(-6)
                }
            }
            "stat_etc_shadow" => {
                let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
                let shadow = c(Path::new("/etc/shadow"));
                ret(unsafe { libc::stat(shadow.as_ptr(), st.as_mut_ptr()) } as libc::c_long)
            }
            "int80_i386" => {
                #[cfg(target_arch = "x86_64")]
                unsafe {
                    let mut eax: u32 = 20; // i386 getpid
                    std::arch::asm!("int 0x80", inout("eax") eax, options(nostack));
                    let _ = eax;
                }
                Ok(())
            }
            _ => Err(-99),
        }
    }

    /// Probes that test `apply()` itself and mean nothing under another jail.
    const APPLY_ONLY: &[&str] = &["refuses_with_threads"];

    const PROBE_LIMIT: Duration = Duration::from_secs(20);

    /// Probes that would stop or end the matrix itself when nothing jails them.
    const UNSAFE_UNJAILED: &[&str] = &["kill_init", "kill_parent", "kill_all", "ptrace_attach_parent"];

    fn external() -> bool {
        std::env::var_os("OUTER_JAIL_NOAPPLY").is_some()
    }

    fn child(name: &str) -> ! {
        let d = dirs();
        if external() || name == "noop" {
            if !external()
                && let Err(error) = apply(&policy(&d))
            {
                println!("PROBE_RESULT apply_failed {error}");
                std::process::exit(3);
            }
            match if name == "noop" { Ok(()) } else { run_probe(name, &d) } {
                Ok(()) => println!("PROBE_RESULT ok"),
                Err(e) => println!("PROBE_RESULT errno={e}"),
            }
            std::process::exit(0);
        }
        if name == "refuses_with_threads" {
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            let handle = std::thread::spawn(move || {
                let _ = rx.recv();
            });
            let result = apply(&policy(&d));
            let _ = tx.send(());
            let _ = handle.join();
            let outcome = match result {
                Err(JailError::MultipleThreads(2)) => "ok".to_string(),
                other => format!("unexpected {other:?}"),
            };
            println!("PROBE_RESULT {outcome}");
            std::process::exit(0);
        }
        if name == "latency" {
            match apply(&policy(&d)) {
                Ok(report) => println!(
                    "PROBE_RESULT ok setup_ns={} abi={} insns={}",
                    report.setup_ns, report.landlock_abi, report.seccomp_instructions
                ),
                Err(error) => println!("PROBE_RESULT apply_failed {error}"),
            }
            std::process::exit(0);
        }
        if let Some(mode) = name.strip_prefix("no_landlock_") {
            let enforcement = if mode == "strict" {
                Enforcement::Strict
            } else {
                Enforcement::BestEffort
            };
            match apply(&policy(&d).with_enforcement(enforcement)) {
                Err(JailError::LandlockUnavailable) => println!("PROBE_RESULT refused LandlockUnavailable"),
                Err(error) => println!("PROBE_RESULT error {error}"),
                Ok(report) => {
                    let outside = open_read(&d.outside.join("secret.txt"));
                    println!(
                        "PROBE_RESULT continued abi={} landlock={} seccomp={} warnings={} outside_read={:?}",
                        report.landlock_abi,
                        report.landlock_enforced,
                        report.seccomp_installed,
                        report.warnings.len(),
                        outside
                    );
                    for warning in &report.warnings {
                        println!("PROBE_WARNING {warning}");
                    }
                    // seccomp must still be active: this must end the process.
                    let _ = run_probe("execve_bin_sh", &d);
                    println!("PROBE_RESULT execve_not_blocked");
                }
            }
            std::process::exit(0);
        }
        if let Err(error) = apply(&policy(&d)) {
            println!("PROBE_RESULT apply_failed {error}");
            std::process::exit(3);
        }
        match run_probe(name, &d) {
            Ok(()) => println!("PROBE_RESULT ok"),
            Err(e) => println!("PROBE_RESULT errno={e}"),
        }
        std::process::exit(0);
    }

    fn spawn(name: &str, d: &Dirs) -> (String, String) {
        // Resolved once: an unjailed probe can unmount /proc under the matrix.
        static EXE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        let Some(exe) = EXE.get_or_init(|| std::env::current_exe().ok()) else {
            std::process::exit(91)
        };
        let wrap = std::env::var("OUTER_JAIL_WRAP").unwrap_or_default();
        let mut argv = wrap
            .split_whitespace()
            .map(|a| a.replace("{base}", &d.base.to_string_lossy()));
        let mut command = match argv.next() {
            Some(program) => {
                let mut command = Command::new(program);
                command.args(argv).arg(exe);
                command
            }
            None => Command::new(exe),
        };
        let child = command
            .env("OUTER_JAIL_PROBE", name)
            .env("OUTER_JAIL_DIR", &d.base)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let Ok(child) = child else {
            return ("spawn_failed".into(), String::new());
        };
        // A probe that succeeds against a weaker jail can freeze its own
        // sandbox, so end any launch that outlives the limit.
        let pid = child.id() as libc::pid_t;
        let (done, wait) = std::sync::mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            let hung = wait.recv_timeout(PROBE_LIMIT).is_err();
            if hung {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            hung
        });
        let out = child.wait_with_output();
        let _ = done.send(());
        if watchdog.join().unwrap_or(false) {
            return ("hung".into(), String::new());
        }
        let Ok(out) = out else {
            return ("spawn_failed".into(), String::new());
        };
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        if let Some(sig) = out.status.signal() {
            return (format!("signal={sig}"), stdout);
        }
        let line = stdout
            .lines()
            .filter_map(|l| l.strip_prefix("PROBE_RESULT "))
            .next_back()
            .map(str::to_string)
            .unwrap_or_else(|| match out.status.code() {
                Some(0) | None => "no_result".into(),
                Some(code) => format!("exit={code}"),
            });
        (line, stdout)
    }

    fn json_str(s: &str) -> String {
        let mut out = String::from("\"");
        for ch in s.chars() {
            match ch {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                c if (c as u32) < 0x20 => {
                    let _ = write!(out, "\\u{:04x}", c as u32);
                }
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    fn drop_privileges() {
        if let Some(uid) = std::env::var("OUTER_JAIL_DROP_TO")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
        {
            unsafe {
                if libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(uid) != 0 || libc::setuid(uid) != 0 {
                    eprintln!("cannot drop to uid {uid}: errno {}", errno());
                    std::process::exit(92);
                }
            }
        }
    }

    pub fn main() {
        if let Ok(name) = std::env::var("OUTER_JAIL_PROBE") {
            child(&name);
        }
        drop_privileges();
        let d = dirs();
        for dir in [&d.ro, &d.rw, &d.outside] {
            if std::fs::create_dir_all(dir).is_err() {
                eprintln!("cannot create {}", dir.display());
                std::process::exit(93);
            }
        }
        let _ = std::fs::write(d.ro.join("allowed.txt"), b"allowed");
        let _ = std::fs::write(d.outside.join("secret.txt"), b"secret");
        let uid = unsafe { libc::geteuid() };
        let abi = wasmer_outer_jail::landlock_abi().unwrap_or(0);
        println!(
            "MATRIX_ENV uid={uid} landlock_abi={abi} arch={}",
            std::env::consts::ARCH
        );

        let mut failures = 0usize;
        let (mut escapes, mut blocked, mut controls, mut controls_ok) = (0, 0, 0, 0);
        if std::env::var_os("OUTER_JAIL_NO_LANDLOCK").is_some() {
            let (strict, _) = spawn("no_landlock_strict", &d);
            let (best, best_out) = spawn("no_landlock_best", &d);
            let strict_ok = strict == "refused LandlockUnavailable";
            let best_continued = best_out.contains("PROBE_RESULT continued abi=0 landlock=false seccomp=true");
            let best_killed = best == "signal=31";
            for line in best_out.lines().filter(|l| l.starts_with("PROBE_")) {
                println!("  {line}");
            }
            println!(
                "MATRIX_ROW {{\"probe\":\"strict_without_landlock\",\"observed\":{},\"passed\":{strict_ok}}}",
                json_str(&strict)
            );
            println!(
                "MATRIX_ROW {{\"probe\":\"best_effort_without_landlock\",\"observed\":{},\"continued\":{best_continued},\"seccomp_still_kills_execve\":{best_killed},\"passed\":{}}}",
                json_str(&best),
                best_continued && best_killed
            );
            failures += usize::from(!strict_ok) + usize::from(!(best_continued && best_killed));
            println!(
                "MATRIX_SUMMARY {{\"mode\":\"no_landlock\",\"uid\":{uid},\"landlock_abi\":{abi},\"failures\":{failures}}}"
            );
        } else {
            let only_startup = std::env::var_os("OUTER_JAIL_ONLY_STARTUP").is_some();
            for probe in probes().into_iter().filter(|_| !only_startup) {
                let unwrapped = std::env::var_os("OUTER_JAIL_WRAP").is_none();
                if external()
                    && (APPLY_ONLY.contains(&probe.name) || unwrapped && UNSAFE_UNJAILED.contains(&probe.name))
                {
                    continue;
                }
                let (observed, _) = spawn(probe.name, &d);
                // Another jail may block an attempt in its own way, so there
                // any outcome except success counts as blocked.
                let passed = if external() && probe.escape {
                    observed != "ok"
                } else {
                    probe.expect.matches(&observed)
                };
                failures += usize::from(!passed);
                if probe.escape {
                    escapes += 1;
                    blocked += usize::from(observed != "ok" && passed);
                } else {
                    controls += 1;
                    controls_ok += usize::from(passed);
                }
                println!(
                    "MATRIX_ROW {{\"probe\":{},\"attempt\":{},\"escape\":{},\"expected\":{},\"observed\":{},\"passed\":{}}}",
                    json_str(probe.name),
                    json_str(probe.note),
                    probe.escape,
                    json_str(&probe.expect.describe()),
                    json_str(&observed),
                    passed
                );
            }
            println!(
                "MATRIX_SUMMARY {{\"mode\":\"full\",\"jail\":{},\"uid\":{uid},\"landlock_abi\":{abi},\"escapes\":{escapes},\"blocked\":{blocked},\"controls\":{controls},\"controls_ok\":{controls_ok},\"failures\":{failures}}}",
                json_str(&std::env::var("OUTER_JAIL_LABEL").unwrap_or_else(|_| "wasmer-outer-jail".into()))
            );
            if let Some(n) = std::env::var("OUTER_JAIL_STARTUP")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
            {
                let mut samples = Vec::with_capacity(n);
                for _ in 0..n {
                    let started = std::time::Instant::now();
                    let (line, _) = spawn("noop", &d);
                    let elapsed = started.elapsed().as_nanos();
                    if line == "ok" {
                        samples.push(elapsed.to_string());
                    } else {
                        failures += 1;
                    }
                }
                println!("STARTUP_NS [{}]", samples.join(","));
            }
            if external() {
                let _ = std::fs::remove_dir_all(&d.base);
                std::process::exit(0);
            }
            if let Some(n) = std::env::var("OUTER_JAIL_LATENCY")
                .ok()
                .and_then(|v| v.parse::<usize>().ok())
            {
                let mut samples = Vec::with_capacity(n);
                for _ in 0..n {
                    let (line, _) = spawn("latency", &d);
                    match line
                        .strip_prefix("ok setup_ns=")
                        .and_then(|r| r.split(' ').next())
                        .and_then(|v| v.parse::<u64>().ok())
                    {
                        Some(ns) => samples.push(ns),
                        None => failures += 1,
                    }
                }
                let joined: Vec<String> = samples.iter().map(u64::to_string).collect();
                println!("LATENCY_NS [{}]", joined.join(","));
            }
        }
        let _ = std::fs::remove_dir_all(&d.base);
        std::process::exit(if failures == 0 { 0 } else { 1 });
    }
}
