//! Host-independent tests for policy validation, Landlock planning and the
//! generated seccomp program. They run on macOS and on Linux.

use crate::landlock::{self, READ_ONLY_ACCESS, READ_WRITE_ACCESS, fs, net};
use crate::seccomp::{
    self, Arch, SECCOMP_RET_ALLOW, SECCOMP_RET_ERRNO, SECCOMP_RET_KILL_PROCESS, SECCOMP_RET_LOG, SeccompData,
    SockFilter,
};
use crate::syscalls::SYSCALLS;
use crate::{Enforcement, JailError, NetworkMode, OuterJailPolicy, ViolationAction};

const PID: u32 = 4242;
const ARCHES: [Arch; 2] = [Arch::X86_64, Arch::Aarch64];

fn program(policy: &OuterJailPolicy, arch: Arch) -> Vec<SockFilter> {
    match seccomp::build_program(policy, arch, PID) {
        Ok(program) => program,
        Err(error) => unreachable!("program must build: {error}"),
    }
}

fn run(program: &[SockFilter], arch: Arch, name: &str, args: [u64; 6]) -> u32 {
    let Some(nr) = arch.syscall(name) else {
        unreachable!("{name} missing on {arch:?}")
    };
    let data = SeccompData {
        nr: nr as i32,
        arch: arch.audit_arch(),
        instruction_pointer: 0,
        args,
    };
    match seccomp::evaluate(program, &data) {
        Some(ret) => ret,
        None => unreachable!("malformed program for {name}"),
    }
}

fn errno(e: u32) -> u32 {
    SECCOMP_RET_ERRNO | e
}

#[test]
fn every_rule_name_is_in_the_table() {
    let policy = OuterJailPolicy::new().with_network(NetworkMode::Tcp {
        bind: vec![],
        connect: vec![],
    });
    for arch in ARCHES {
        for rule in seccomp::rules(&policy, arch, PID) {
            assert!(
                SYSCALLS.iter().any(|e| e.name == rule.name),
                "unknown syscall {}",
                rule.name
            );
        }
    }
}

#[test]
fn program_is_well_formed_for_every_number() {
    for arch in ARCHES {
        for network in [
            NetworkMode::None,
            NetworkMode::UnixOnly,
            NetworkMode::Tcp {
                bind: vec![80],
                connect: vec![],
            },
        ] {
            let p = program(&OuterJailPolicy::new().with_network(network), arch);
            assert!(p.len() < seccomp::BPF_MAXINSNS);
            assert_eq!(p.last().map(|i| i.code), Some(0x06), "must end in RET");
            for (pc, insn) in p.iter().enumerate() {
                if insn.code & 0x07 == 0x05 {
                    assert!(
                        pc + 1 + usize::from(insn.jt.max(insn.jf)) < p.len(),
                        "jump out of range at {pc}"
                    );
                }
            }
            for nr in 0..1024 {
                let data = SeccompData {
                    nr,
                    arch: arch.audit_arch(),
                    instruction_pointer: 0,
                    args: [u64::MAX; 6],
                };
                assert!(seccomp::evaluate(&p, &data).is_some(), "nr {nr} fell off the program");
            }
        }
    }
}

#[test]
fn runtime_calls_are_allowed() {
    let names = [
        "futex",
        "read",
        "write",
        "mmap",
        "mprotect",
        "munmap",
        "madvise",
        "rt_sigaction",
        "rt_sigreturn",
        "sigaltstack",
        "memfd_create",
        "fcntl",
        "openat",
        "newfstatat",
        "statx",
        "getdents64",
        "mkdirat",
        "unlinkat",
        "renameat2",
        "ftruncate",
        "fsync",
        "getrandom",
        "clock_gettime",
        "sched_getaffinity",
        "rseq",
        "set_robust_list",
        "exit_group",
        "exit",
    ];
    for arch in ARCHES {
        let p = program(&OuterJailPolicy::new(), arch);
        for name in names {
            // PROT_READ | PROT_EXEC for mmap/mprotect, harmless zeros elsewhere.
            let args = [0, 4096, 0x5, 0x22, u64::MAX, 0];
            assert_eq!(run(&p, arch, name, args), SECCOMP_RET_ALLOW, "{name} on {arch:?}");
        }
    }
}

#[test]
fn escape_calls_end_the_process() {
    let names = [
        "execve",
        "execveat",
        "ptrace",
        "mount",
        "umount2",
        "unshare",
        "setns",
        "bpf",
        "init_module",
        "finit_module",
        "delete_module",
        "keyctl",
        "add_key",
        "request_key",
        "pivot_root",
        "chroot",
        "kexec_load",
        "perf_event_open",
        "process_vm_readv",
        "process_vm_writev",
        "userfaultfd",
        "io_uring_setup",
        "personality",
        "setuid",
        "seccomp",
        "landlock_create_ruleset",
        "open_by_handle_at",
        "pidfd_getfd",
        "tkill",
        "mknodat",
    ];
    for arch in ARCHES {
        let p = program(&OuterJailPolicy::new(), arch);
        for name in names {
            assert_eq!(
                run(&p, arch, name, [0; 6]),
                SECCOMP_RET_KILL_PROCESS,
                "{name} on {arch:?}"
            );
        }
    }
    let p = program(&OuterJailPolicy::new(), Arch::X86_64);
    for name in ["fork", "vfork", "iopl", "ioperm"] {
        assert_eq!(run(&p, Arch::X86_64, name, [0; 6]), SECCOMP_RET_KILL_PROCESS, "{name}");
    }
}

#[test]
fn foreign_architecture_and_x32_are_killed() {
    for arch in ARCHES {
        let p = program(&OuterJailPolicy::new(), arch);
        let data = SeccompData {
            nr: 0,
            arch: 0x4000_0003, /* AUDIT_ARCH_I386 */
            instruction_pointer: 0,
            args: [0; 6],
        };
        assert_eq!(seccomp::evaluate(&p, &data), Some(SECCOMP_RET_KILL_PROCESS));
    }
    let p = program(&OuterJailPolicy::new(), Arch::X86_64);
    let data = SeccompData {
        nr: 0x4000_0000,
        arch: Arch::X86_64.audit_arch(),
        instruction_pointer: 0,
        args: [0; 6],
    };
    assert_eq!(seccomp::evaluate(&p, &data), Some(SECCOMP_RET_KILL_PROCESS));
}

#[test]
fn clone_only_creates_threads() {
    const THREAD: u64 = 0x0001_0000
        | 0x0000_0100
        | 0x0000_0200
        | 0x0000_0400
        | 0x0000_0800
        | 0x0008_0000
        | 0x0010_0000
        | 0x0020_0000
        | 0x0040_0000;
    for arch in ARCHES {
        let p = program(&OuterJailPolicy::new(), arch);
        assert_eq!(run(&p, arch, "clone", [THREAD, 0, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(
            run(&p, arch, "clone", [17 /* SIGCHLD: fork */, 0, 0, 0, 0, 0]),
            errno(1)
        );
        assert_eq!(
            run(&p, arch, "clone", [THREAD | 0x1000_0000 /* NEWUSER */, 0, 0, 0, 0, 0]),
            errno(1)
        );
        assert_eq!(
            run(&p, arch, "clone", [THREAD | 0x4000_0000 /* NEWNET */, 0, 0, 0, 0, 0]),
            errno(1)
        );
        assert_eq!(
            run(&p, arch, "clone", [0x0001_0000 /* THREAD without VM */, 0, 0, 0, 0, 0]),
            errno(1)
        );
        assert_eq!(run(&p, arch, "clone3", [0; 6]), errno(38));
    }
}

#[test]
fn signals_and_limits_only_target_self() {
    for arch in ARCHES {
        let p = program(&OuterJailPolicy::new(), arch);
        assert_eq!(
            run(&p, arch, "kill", [u64::from(PID), 6, 0, 0, 0, 0]),
            SECCOMP_RET_ALLOW
        );
        assert_eq!(
            run(&p, arch, "tgkill", [u64::from(PID), 7, 6, 0, 0, 0]),
            SECCOMP_RET_ALLOW
        );
        for other in [0u64, 1, u64::from(u32::MAX) /* -1 */, u64::from(PID + 1)] {
            assert_eq!(run(&p, arch, "kill", [other, 9, 0, 0, 0, 0]), errno(1), "kill({other})");
            assert_eq!(run(&p, arch, "tgkill", [other, 7, 9, 0, 0, 0]), errno(1));
        }
        assert_eq!(run(&p, arch, "prlimit64", [0, 7, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(run(&p, arch, "prlimit64", [1, 7, 1, 0, 0, 0]), errno(1));
        assert_eq!(run(&p, arch, "sched_setaffinity", [1, 8, 0, 0, 0, 0]), errno(1));
    }
}

#[test]
fn sockets_follow_the_network_mode() {
    for arch in ARCHES {
        let none = program(&OuterJailPolicy::new(), arch);
        for family in [1u64, 2, 10, 16 /* NETLINK */, 17 /* PACKET */] {
            assert_eq!(run(&none, arch, "socket", [family, 1, 0, 0, 0, 0]), errno(13));
        }
        assert_eq!(run(&none, arch, "socketpair", [1, 1, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(run(&none, arch, "socketpair", [2, 1, 0, 0, 0, 0]), errno(13));
        assert_eq!(run(&none, arch, "connect", [3, 0, 0, 0, 0, 0]), errno(13));
        // High bits are ignored by the kernel for an int argument.
        assert_eq!(run(&none, arch, "socket", [(1 << 32) | 2, 1, 0, 0, 0, 0]), errno(13));

        let unix = program(&OuterJailPolicy::new().with_network(NetworkMode::UnixOnly), arch);
        assert_eq!(run(&unix, arch, "socket", [1, 1, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(run(&unix, arch, "socket", [2, 1, 0, 0, 0, 0]), errno(13));
        assert_eq!(run(&unix, arch, "connect", [3, 0, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);

        let tcp = program(
            &OuterJailPolicy::new().with_network(NetworkMode::Tcp {
                bind: vec![],
                connect: vec![443],
            }),
            arch,
        );
        assert_eq!(run(&tcp, arch, "socket", [2, 1, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(run(&tcp, arch, "socket", [10, 1, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(run(&tcp, arch, "socket", [17, 3, 0, 0, 0, 0]), errno(13));
    }
}

#[test]
fn write_execute_mappings_are_refused() {
    for arch in ARCHES {
        let p = program(&OuterJailPolicy::new(), arch);
        for name in ["mmap", "mprotect", "pkey_mprotect"] {
            assert_eq!(run(&p, arch, name, [0, 4096, 0x7, 0x22, 0, 0]), errno(13), "{name} RWX");
            assert_eq!(run(&p, arch, name, [0, 4096, 0x6, 0x22, 0, 0]), errno(13), "{name} WX");
            assert_eq!(
                run(&p, arch, name, [0, 4096, 0x3, 0x22, 0, 0]),
                SECCOMP_RET_ALLOW,
                "{name} RW"
            );
            assert_eq!(
                run(&p, arch, name, [0, 4096, 0x5, 0x22, 0, 0]),
                SECCOMP_RET_ALLOW,
                "{name} RX"
            );
        }
        let lax = program(&OuterJailPolicy::new().with_deny_write_execute(false), arch);
        assert_eq!(run(&lax, arch, "mprotect", [0, 4096, 0x7, 0, 0, 0]), SECCOMP_RET_ALLOW);
    }
}

#[test]
fn ioctl_prctl_and_metadata_rules() {
    for arch in ARCHES {
        let p = program(&OuterJailPolicy::new(), arch);
        assert_eq!(run(&p, arch, "ioctl", [0, 0x5401, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(run(&p, arch, "ioctl", [0, 0x5412 /* TIOCSTI */, 0, 0, 0, 0]), errno(25));
        assert_eq!(run(&p, arch, "prctl", [15, 0, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(
            run(&p, arch, "prctl", [22 /* PR_SET_SECCOMP */, 0, 0, 0, 0, 0]),
            errno(22)
        );
        assert_eq!(
            run(&p, arch, "prctl", [38 /* PR_SET_NO_NEW_PRIVS */, 0, 0, 0, 0, 0]),
            errno(22)
        );
        assert_eq!(run(&p, arch, "utimensat", [3, 0, 0, 0, 0, 0]), SECCOMP_RET_ALLOW);
        assert_eq!(run(&p, arch, "utimensat", [3, 0x7fff_0000, 0, 0, 0, 0]), errno(1));
        assert_eq!(run(&p, arch, "utimensat", [3, 1 << 32, 0, 0, 0, 0]), errno(1));
        for name in ["truncate", "fchmodat", "fchownat", "setxattr", "removexattr"] {
            assert_eq!(run(&p, arch, name, [0; 6]), errno(1), "{name}");
        }
    }
    let p = program(&OuterJailPolicy::new(), Arch::X86_64);
    assert_eq!(
        run(&p, Arch::X86_64, "arch_prctl", [0x1002, 0, 0, 0, 0, 0]),
        SECCOMP_RET_ALLOW
    );
    assert_eq!(
        run(
            &p,
            Arch::X86_64,
            "arch_prctl",
            [0x1021 /* ARCH_GET_CPUID */, 0, 0, 0, 0, 0]
        ),
        errno(22)
    );
}

#[test]
fn violation_action_changes_only_the_default() {
    for arch in ARCHES {
        let eperm = program(
            &OuterJailPolicy::new().with_violation_action(ViolationAction::Errno(1)),
            arch,
        );
        assert_eq!(run(&eperm, arch, "execve", [0; 6]), errno(1));
        assert_eq!(run(&eperm, arch, "read", [0; 6]), SECCOMP_RET_ALLOW);
        let log = program(
            &OuterJailPolicy::new().with_violation_action(ViolationAction::Log),
            arch,
        );
        assert_eq!(run(&log, arch, "ptrace", [0; 6]), SECCOMP_RET_LOG);
        // Wrong architecture is always fatal, whatever the action.
        let data = SeccompData {
            nr: 0,
            arch: 0x4000_0003,
            instruction_pointer: 0,
            args: [0; 6],
        };
        assert_eq!(seccomp::evaluate(&log, &data), Some(SECCOMP_RET_KILL_PROCESS));
    }
}

#[test]
fn interpreter_rejects_malformed_programs() {
    let data = SeccompData {
        nr: 0,
        arch: 0,
        instruction_pointer: 0,
        args: [0; 6],
    };
    assert_eq!(seccomp::evaluate(&[], &data), None);
    let bad_jump = [SockFilter {
        code: 0x15,
        jt: 9,
        jf: 9,
        k: 0,
    }];
    assert_eq!(seccomp::evaluate(&bad_jump, &data), None);
    let bad_load = [
        SockFilter {
            code: 0x20,
            jt: 0,
            jf: 0,
            k: 62,
        },
        SockFilter {
            code: 0x06,
            jt: 0,
            jf: 0,
            k: 0,
        },
    ];
    assert_eq!(seccomp::evaluate(&bad_load, &data), None);
    let unknown = [SockFilter {
        code: 0x07,
        jt: 0,
        jf: 0,
        k: 0,
    }];
    assert_eq!(seccomp::evaluate(&unknown, &data), None);
}

#[test]
fn policy_validation() {
    assert!(
        OuterJailPolicy::new()
            .with_read_only("relative/path")
            .validate()
            .is_err()
    );
    assert!(
        OuterJailPolicy::new()
            .with_violation_action(ViolationAction::Errno(0))
            .validate()
            .is_err()
    );
    assert!(
        OuterJailPolicy::new()
            .with_violation_action(ViolationAction::Errno(5000))
            .validate()
            .is_err()
    );
    assert!(
        OuterJailPolicy::new()
            .with_read_only("/usr")
            .with_read_write("/tmp")
            .validate()
            .is_ok()
    );
}

#[test]
fn landlock_plan_by_abi() {
    let policy = OuterJailPolicy::new().with_read_only("/ro").with_read_write("/rw");
    assert_eq!(landlock::plan(&policy, 0), Err(JailError::LandlockUnavailable));
    let best = policy.clone().with_enforcement(Enforcement::BestEffort);
    let p0 = match landlock::plan(&best, 0) {
        Ok(p) => p,
        Err(e) => unreachable!("{e}"),
    };
    assert_eq!(p0.handled_fs, 0);
    assert!(!p0.warnings.is_empty());
    let expected = [
        (1, 0x1FFF),
        (2, 0x3FFF),
        (3, 0x7FFF),
        (4, 0x7FFF),
        (5, 0xFFFF),
        (6, 0xFFFF),
        (7, 0xFFFF),
    ];
    for (abi, handled) in expected {
        let p = match landlock::plan(&policy, abi) {
            Ok(p) => p,
            Err(e) => unreachable!("{e}"),
        };
        assert_eq!(p.handled_fs, handled, "abi {abi}");
        assert_eq!(
            p.handled_net,
            if abi >= 4 { net::BIND_TCP | net::CONNECT_TCP } else { 0 }
        );
        assert_eq!(p.scoped != 0, abi >= 6);
        assert_eq!(p.paths.len(), 3, "ro, rw and /proc/self");
        for rule in &p.paths {
            assert_eq!(rule.access & fs::EXECUTE, 0, "never grant execute");
            assert_eq!(rule.access & !handled, 0, "only handled rights");
        }
        assert_eq!(p.paths[0].access, READ_ONLY_ACCESS & handled);
        assert_eq!(p.paths[1].access, READ_WRITE_ACCESS & handled);
    }
    let tcp = policy.clone().with_network(NetworkMode::Tcp {
        bind: vec![8080],
        connect: vec![443],
    });
    assert_eq!(
        landlock::plan(&tcp, 2),
        Err(JailError::LandlockAbiTooOld { needed: 4, found: 2 })
    );
    let tcp_best = tcp.clone().with_enforcement(Enforcement::BestEffort);
    assert!(matches!(landlock::plan(&tcp_best, 2), Ok(p) if p.ports.is_empty() && !p.warnings.is_empty()));
    let p4 = match landlock::plan(&tcp, 4) {
        Ok(p) => p,
        Err(e) => unreachable!("{e}"),
    };
    assert_eq!(p4.ports, vec![(8080, net::BIND_TCP), (443, net::CONNECT_TCP)]);
    let no_proc = policy.with_proc_self(false);
    assert!(matches!(landlock::plan(&no_proc, 2), Ok(p) if p.paths.len() == 2));
}

#[cfg(not(target_os = "linux"))]
#[test]
fn apply_is_unsupported_off_linux() {
    let result = crate::apply(&OuterJailPolicy::new());
    assert!(matches!(result, Err(JailError::Unsupported { .. })), "{result:?}");
    assert_eq!(crate::landlock_abi(), Ok(0));
}

#[cfg(target_os = "linux")]
#[test]
fn syscall_table_matches_libc() {
    let arch = match Arch::current() {
        Some(a) => a,
        None => return,
    };
    macro_rules! check {
        ($($name:ident),* $(,)?) => {$(
            let name = stringify!($name).trim_start_matches("SYS_");
            assert_eq!(arch.syscall(name), Some(libc::$name as u32), "{name}");
        )*};
    }
    check!(
        SYS_read,
        SYS_write,
        SYS_readv,
        SYS_writev,
        SYS_pread64,
        SYS_pwrite64,
        SYS_lseek,
        SYS_close,
        SYS_mmap,
        SYS_munmap,
        SYS_mremap,
        SYS_mprotect,
        SYS_pkey_mprotect,
        SYS_madvise,
        SYS_brk,
        SYS_msync,
        SYS_mincore,
        SYS_membarrier,
        SYS_memfd_create,
        SYS_ftruncate,
        SYS_truncate,
        SYS_fallocate,
        SYS_fsync,
        SYS_fdatasync,
        SYS_flock,
        SYS_fcntl,
        SYS_dup,
        SYS_dup3,
        SYS_pipe2,
        SYS_openat,
        SYS_fstat,
        SYS_newfstatat,
        SYS_statx,
        SYS_statfs,
        SYS_fstatfs,
        SYS_getdents64,
        SYS_readlinkat,
        SYS_faccessat,
        SYS_faccessat2,
        SYS_mkdirat,
        SYS_unlinkat,
        SYS_renameat2,
        SYS_linkat,
        SYS_symlinkat,
        SYS_fchmod,
        SYS_fchmodat,
        SYS_fchown,
        SYS_fchownat,
        SYS_utimensat,
        SYS_getcwd,
        SYS_chdir,
        SYS_fchdir,
        SYS_umask,
        SYS_rt_sigaction,
        SYS_rt_sigprocmask,
        SYS_rt_sigreturn,
        SYS_sigaltstack,
        SYS_kill,
        SYS_tgkill,
        SYS_tkill,
        SYS_clone,
        SYS_clone3,
        SYS_futex,
        SYS_set_robust_list,
        SYS_rseq,
        SYS_set_tid_address,
        SYS_gettid,
        SYS_getpid,
        SYS_sched_yield,
        SYS_sched_getaffinity,
        SYS_sched_setaffinity,
        SYS_exit,
        SYS_exit_group,
        SYS_clock_gettime,
        SYS_clock_nanosleep,
        SYS_nanosleep,
        SYS_gettimeofday,
        SYS_getrandom,
        SYS_ppoll,
        SYS_pselect6,
        SYS_epoll_create1,
        SYS_epoll_ctl,
        SYS_epoll_pwait,
        SYS_eventfd2,
        SYS_getuid,
        SYS_uname,
        SYS_prlimit64,
        SYS_prctl,
        SYS_ioctl,
        SYS_socket,
        SYS_socketpair,
        SYS_connect,
        SYS_bind,
        SYS_listen,
        SYS_accept4,
        SYS_sendto,
        SYS_recvfrom,
        SYS_sendmsg,
        SYS_recvmsg,
        SYS_shutdown,
        SYS_execve,
        SYS_execveat,
        SYS_ptrace,
        SYS_mount,
        SYS_umount2,
        SYS_unshare,
        SYS_setns,
        SYS_bpf,
        SYS_init_module,
        SYS_finit_module,
        SYS_delete_module,
        SYS_keyctl,
        SYS_add_key,
        SYS_request_key,
        SYS_pivot_root,
        SYS_chroot,
        SYS_kexec_load,
        SYS_perf_event_open,
        SYS_process_vm_readv,
        SYS_process_vm_writev,
        SYS_userfaultfd,
        SYS_io_uring_setup,
        SYS_personality,
        SYS_setuid,
        SYS_seccomp,
        SYS_open_by_handle_at,
        SYS_mknodat,
        SYS_pidfd_open,
        SYS_pidfd_getfd,
    );
}
