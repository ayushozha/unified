//! A portable builder for the seccomp-bpf allowlist.
//!
//! The program is plain classic BPF. It is built on any host so it can be
//! unit tested on macOS with [`evaluate`], and installed only on Linux.

use crate::JailError;
use crate::policy::{NetworkMode, OuterJailPolicy, ViolationAction};
use crate::syscalls::SYSCALLS;

/// One classic BPF instruction (`struct sock_filter`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SockFilter {
    /// Opcode.
    pub code: u16,
    /// Jump offset when the condition is true.
    pub jt: u8,
    /// Jump offset when the condition is false.
    pub jf: u8,
    /// Constant operand.
    pub k: u32,
}

/// CPU architecture of the filtered process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    /// x86-64 with the 64-bit system call ABI.
    X86_64,
    /// 64-bit ARM.
    Aarch64,
}

impl Arch {
    /// The architecture this crate was compiled for, if supported.
    pub fn current() -> Option<Self> {
        if cfg!(target_arch = "x86_64") {
            Some(Self::X86_64)
        } else if cfg!(target_arch = "aarch64") {
            Some(Self::Aarch64)
        } else {
            None
        }
    }

    /// The `AUDIT_ARCH_*` value the kernel reports in `seccomp_data.arch`.
    pub fn audit_arch(self) -> u32 {
        match self {
            Self::X86_64 => 0xC000_003E,
            Self::Aarch64 => 0xC000_00B7,
        }
    }

    /// Look up a system call number by name.
    pub fn syscall(self, name: &str) -> Option<u32> {
        let entry = SYSCALLS.iter().find(|entry| entry.name == name)?;
        match self {
            Self::X86_64 => entry.x86_64,
            Self::Aarch64 => entry.aarch64,
        }
    }
}

// Classic BPF opcodes used here.
/// `BPF_LD | BPF_W | BPF_ABS` (class and size bits are zero).
const BPF_LD_W_ABS: u16 = 0x20;
const BPF_JMP_JEQ_K: u16 = 0x05 | 0x10;
const BPF_JMP_JGE_K: u16 = 0x05 | 0x30;
const BPF_ALU_AND_K: u16 = 0x04 | 0x50;
const BPF_RET_K: u16 = 0x06;

/// Seccomp return values.
pub const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
/// Seccomp: fail the call with the errno in the low 16 bits.
pub const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
/// Seccomp: allow and log.
pub const SECCOMP_RET_LOG: u32 = 0x7FFC_0000;
/// Seccomp: allow.
pub const SECCOMP_RET_ALLOW: u32 = 0x7FFF_0000;

/// Linux limit on filter length (`BPF_MAXINSNS`).
pub const BPF_MAXINSNS: usize = 4096;

const X32_SYSCALL_BIT: u32 = 0x4000_0000;
const OFFSET_NR: u32 = 0;
const OFFSET_ARCH: u32 = 4;

fn arg_low(arg: u8) -> u32 {
    16 + 8 * u32::from(arg)
}

fn arg_high(arg: u8) -> u32 {
    arg_low(arg) + 4
}

// errno values are identical on x86-64 and AArch64.
const EPERM: u16 = 1;
const EINVAL: u16 = 22;
const ENOTTY: u16 = 25;
const EACCES: u16 = 13;
const ENOSYS: u16 = 38;

const AF_UNIX: u32 = 1;
const AF_INET: u32 = 2;
const AF_INET6: u32 = 10;

const PROT_WRITE: u32 = 0x2;
const PROT_EXEC: u32 = 0x4;

const CLONE_VM: u32 = 0x0000_0100;
const CLONE_THREAD: u32 = 0x0001_0000;
const CLONE_NAMESPACES: u32 = 0x0002_0000 // CLONE_NEWNS
    | 0x0200_0000 // CLONE_NEWCGROUP
    | 0x0400_0000 // CLONE_NEWUTS
    | 0x0800_0000 // CLONE_NEWIPC
    | 0x1000_0000 // CLONE_NEWUSER
    | 0x2000_0000 // CLONE_NEWPID
    | 0x4000_0000; // CLONE_NEWNET

const PR_GET_DUMPABLE: u32 = 3;
const PR_SET_NAME: u32 = 15;
const PR_GET_NAME: u32 = 16;
const PR_SET_VMA: u32 = 0x5356_4D41;

const TCGETS: u32 = 0x5401;
const TIOCGWINSZ: u32 = 0x5413;
const FIONREAD: u32 = 0x541B;
const FIONBIO: u32 = 0x5421;
const FIONCLEX: u32 = 0x5450;
const FIOCLEX: u32 = 0x5451;

const ARCH_SET_GS: u32 = 0x1001;
const ARCH_SET_FS: u32 = 0x1002;
const ARCH_GET_FS: u32 = 0x1003;
const ARCH_GET_GS: u32 = 0x1004;

/// The outcome of one rule branch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Let the call run.
    Allow,
    /// Fail the call with this errno.
    Errno(u16),
    /// Use the policy's [`ViolationAction`].
    Violation,
}

/// One argument test inside a rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Check {
    /// `(low 32 bits of arg & mask)` equals one of `values`.
    LowIn {
        /// Argument index (0..=5).
        arg: u8,
        /// Mask applied before the comparison.
        mask: u32,
        /// Accepted values after masking.
        values: Vec<u32>,
        /// Result when the test matches.
        then: Verdict,
    },
    /// All 64 bits of the argument are zero.
    Zero64 {
        /// Argument index (0..=5).
        arg: u8,
        /// Result when the test matches.
        then: Verdict,
    },
}

/// A named system call with its argument tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// Kernel name of the call.
    pub name: &'static str,
    /// Tests evaluated in order. The first match decides.
    pub checks: Vec<Check>,
    /// Result when no test matches.
    pub otherwise: Verdict,
}

impl Rule {
    fn allow(name: &'static str) -> Self {
        Self {
            name,
            checks: Vec::new(),
            otherwise: Verdict::Allow,
        }
    }

    fn errno(name: &'static str, errno: u16) -> Self {
        Self {
            name,
            checks: Vec::new(),
            otherwise: Verdict::Errno(errno),
        }
    }

    fn low_in(name: &'static str, arg: u8, values: &[u32], otherwise: Verdict) -> Self {
        Self {
            name,
            checks: vec![Check::LowIn {
                arg,
                mask: u32::MAX,
                values: values.to_vec(),
                then: Verdict::Allow,
            }],
            otherwise,
        }
    }
}

/// Calls that are always allowed. Hot calls come first so the linear scan is
/// short for the common case. Calls missing on an architecture are skipped.
const ALWAYS: &[&str] = &[
    "futex",
    "read",
    "write",
    "munmap",
    "madvise",
    "mremap",
    "sched_yield",
    "clock_gettime",
    "clock_nanosleep",
    "nanosleep",
    "gettimeofday",
    "getrandom",
    "rt_sigprocmask",
    "rt_sigaction",
    "rt_sigreturn",
    "sigaltstack",
    "readv",
    "writev",
    "pread64",
    "pwrite64",
    "preadv",
    "pwritev",
    "preadv2",
    "pwritev2",
    "lseek",
    "close",
    "close_range",
    "brk",
    "msync",
    "mincore",
    "membarrier",
    "memfd_create",
    "ftruncate",
    "fallocate",
    "fsync",
    "fdatasync",
    "flock",
    "fcntl",
    "dup",
    "dup2",
    "dup3",
    "pipe",
    "pipe2",
    "open",
    "openat",
    "fstat",
    "newfstatat",
    "stat",
    "lstat",
    "statx",
    "statfs",
    "fstatfs",
    "getdents64",
    "readlinkat",
    "readlink",
    "faccessat",
    "faccessat2",
    "access",
    "mkdirat",
    "mkdir",
    "unlinkat",
    "unlink",
    "rmdir",
    "renameat",
    "renameat2",
    "rename",
    "linkat",
    "link",
    "symlinkat",
    "symlink",
    "fchmod",
    "getcwd",
    "chdir",
    "fchdir",
    "umask",
    "set_robust_list",
    "rseq",
    "set_tid_address",
    "gettid",
    "getpid",
    "getppid",
    "sched_getaffinity",
    "sched_getparam",
    "sched_getscheduler",
    "sched_get_priority_max",
    "sched_get_priority_min",
    "exit",
    "exit_group",
    "restart_syscall",
    "clock_getres",
    "ppoll",
    "poll",
    "pselect6",
    "select",
    "epoll_create",
    "epoll_create1",
    "epoll_ctl",
    "epoll_wait",
    "epoll_pwait",
    "epoll_pwait2",
    "eventfd",
    "eventfd2",
    "timerfd_create",
    "timerfd_settime",
    "timerfd_gettime",
    "getuid",
    "geteuid",
    "getgid",
    "getegid",
    "getgroups",
    "getresuid",
    "getresgid",
    "uname",
    "sysinfo",
    "getrusage",
    "getrlimit",
    "setrlimit",
    "getcpu",
    "mbind",
    "get_mempolicy",
    "set_mempolicy",
    // Operations on descriptors that already exist (for example a socket stdin).
    "sendto",
    "recvfrom",
    "sendmsg",
    "recvmsg",
    "sendmmsg",
    "recvmmsg",
    "shutdown",
    "getsockopt",
    "setsockopt",
    "getsockname",
    "getpeername",
];

/// Metadata calls by path that Landlock (ABI <= 6) cannot mediate. They fail
/// with `EPERM` instead of ending the process so libraries degrade gracefully.
const PATH_METADATA_EPERM: &[&str] = &[
    "truncate",
    "fchmodat",
    "fchmodat2",
    "chmod",
    "fchownat",
    "chown",
    "lchown",
    "fchown",
    "setxattr",
    "lsetxattr",
    "fsetxattr",
    "removexattr",
    "lremovexattr",
    "fremovexattr",
];

/// The rules for `policy` on `arch`, in emission order.
pub fn rules(policy: &OuterJailPolicy, arch: Arch, own_pid: u32) -> Vec<Rule> {
    let mut rules: Vec<Rule> = Vec::new();
    // Memory mappings first: the JIT and CoW paths call these often.
    for name in ["mmap", "mprotect", "pkey_mprotect"] {
        if policy.deny_write_execute {
            rules.push(Rule {
                name,
                checks: vec![Check::LowIn {
                    arg: 2,
                    mask: PROT_WRITE | PROT_EXEC,
                    values: vec![PROT_WRITE | PROT_EXEC],
                    then: Verdict::Errno(EACCES),
                }],
                otherwise: Verdict::Allow,
            });
        } else {
            rules.push(Rule::allow(name));
        }
    }
    rules.extend(ALWAYS.iter().map(|name| Rule::allow(name)));
    // Threads only: CLONE_THREAD and CLONE_VM set, no namespace flags.
    rules.push(Rule {
        name: "clone",
        checks: vec![Check::LowIn {
            arg: 0,
            mask: CLONE_THREAD | CLONE_VM | CLONE_NAMESPACES,
            values: vec![CLONE_THREAD | CLONE_VM],
            then: Verdict::Allow,
        }],
        otherwise: Verdict::Errno(EPERM),
    });
    // clone3 keeps flags in memory where BPF cannot read them. glibc falls
    // back to clone on ENOSYS, like Chromium, minijail and Docker expect.
    rules.push(Rule::errno("clone3", ENOSYS));
    // Signals only to our own process.
    rules.push(Rule::low_in("kill", 0, &[own_pid], Verdict::Errno(EPERM)));
    rules.push(Rule::low_in("tgkill", 0, &[own_pid], Verdict::Errno(EPERM)));
    rules.push(Rule::low_in(
        "sched_setaffinity",
        0,
        &[0, own_pid],
        Verdict::Errno(EPERM),
    ));
    rules.push(Rule::low_in("prlimit64", 0, &[0, own_pid], Verdict::Errno(EPERM)));
    rules.push(Rule::low_in(
        "prctl",
        0,
        &[PR_SET_NAME, PR_GET_NAME, PR_SET_VMA, PR_GET_DUMPABLE],
        Verdict::Errno(EINVAL),
    ));
    rules.push(Rule::low_in(
        "ioctl",
        1,
        &[TCGETS, TIOCGWINSZ, FIONREAD, FIONBIO, FIONCLEX, FIOCLEX],
        Verdict::Errno(ENOTTY),
    ));
    if arch == Arch::X86_64 {
        rules.push(Rule::low_in(
            "arch_prctl",
            0,
            &[ARCH_SET_GS, ARCH_SET_FS, ARCH_GET_FS, ARCH_GET_GS],
            Verdict::Errno(EINVAL),
        ));
    }
    // Timestamps by descriptor only (pathname argument NULL).
    rules.push(Rule {
        name: "utimensat",
        checks: vec![Check::Zero64 {
            arg: 1,
            then: Verdict::Allow,
        }],
        otherwise: Verdict::Errno(EPERM),
    });
    rules.extend(PATH_METADATA_EPERM.iter().map(|name| Rule::errno(name, EPERM)));
    // Sockets by network mode.
    let (families, connectable): (&[u32], bool) = match policy.network {
        NetworkMode::None => (&[], false),
        NetworkMode::UnixOnly => (&[AF_UNIX], true),
        NetworkMode::Tcp { .. } => (&[AF_UNIX, AF_INET, AF_INET6], true),
    };
    rules.push(Rule::low_in("socket", 0, families, Verdict::Errno(EACCES)));
    rules.push(Rule::low_in("socketpair", 0, &[AF_UNIX], Verdict::Errno(EACCES)));
    for name in ["connect", "bind", "listen", "accept", "accept4"] {
        rules.push(if connectable {
            Rule::allow(name)
        } else {
            Rule::errno(name, EACCES)
        });
    }
    rules
}

fn violation_ret(action: ViolationAction) -> u32 {
    match action {
        ViolationAction::KillProcess => SECCOMP_RET_KILL_PROCESS,
        ViolationAction::Errno(errno) => SECCOMP_RET_ERRNO | u32::from(errno),
        ViolationAction::Log => SECCOMP_RET_LOG,
    }
}

fn verdict_ret(verdict: Verdict, action: ViolationAction) -> u32 {
    match verdict {
        Verdict::Allow => SECCOMP_RET_ALLOW,
        Verdict::Errno(errno) => SECCOMP_RET_ERRNO | u32::from(errno & 0x0FFF),
        Verdict::Violation => violation_ret(action),
    }
}

fn stmt(code: u16, k: u32) -> SockFilter {
    SockFilter { code, jt: 0, jf: 0, k }
}

fn jump(code: u16, k: u32, jt: u8, jf: u8) -> SockFilter {
    SockFilter { code, jt, jf, k }
}

fn emit_block(rule: &Rule, action: ViolationAction) -> Vec<SockFilter> {
    let mut out = Vec::new();
    for check in &rule.checks {
        match check {
            Check::LowIn {
                arg,
                mask,
                values,
                then,
            } => {
                out.push(stmt(BPF_LD_W_ABS, arg_low(*arg)));
                if *mask != u32::MAX {
                    out.push(stmt(BPF_ALU_AND_K, *mask));
                }
                for value in values {
                    out.push(jump(BPF_JMP_JEQ_K, *value, 0, 1));
                    out.push(stmt(BPF_RET_K, verdict_ret(*then, action)));
                }
            }
            Check::Zero64 { arg, then } => {
                out.push(stmt(BPF_LD_W_ABS, arg_low(*arg)));
                out.push(jump(BPF_JMP_JEQ_K, 0, 0, 3));
                out.push(stmt(BPF_LD_W_ABS, arg_high(*arg)));
                out.push(jump(BPF_JMP_JEQ_K, 0, 0, 1));
                out.push(stmt(BPF_RET_K, verdict_ret(*then, action)));
            }
        }
    }
    out.push(stmt(BPF_RET_K, verdict_ret(rule.otherwise, action)));
    out
}

/// Build the complete seccomp program for `policy` on `arch`.
///
/// `own_pid` is embedded so `kill`, `tgkill`, `prlimit64` and
/// `sched_setaffinity` can only target the jailed process itself.
pub fn build_program(policy: &OuterJailPolicy, arch: Arch, own_pid: u32) -> Result<Vec<SockFilter>, JailError> {
    let action = policy.violation;
    let mut program = vec![
        stmt(BPF_LD_W_ABS, OFFSET_ARCH),
        jump(BPF_JMP_JEQ_K, arch.audit_arch(), 1, 0),
        // A foreign ABI (for example int 0x80 on x86-64) always ends the process.
        stmt(BPF_RET_K, SECCOMP_RET_KILL_PROCESS),
        stmt(BPF_LD_W_ABS, OFFSET_NR),
    ];
    if arch == Arch::X86_64 {
        program.push(jump(BPF_JMP_JGE_K, X32_SYSCALL_BIT, 0, 1));
        program.push(stmt(BPF_RET_K, SECCOMP_RET_KILL_PROCESS));
    }
    let mut seen = Vec::new();
    for rule in rules(policy, arch, own_pid) {
        let Some(nr) = arch.syscall(rule.name) else { continue };
        if seen.contains(&nr) {
            return Err(JailError::InvalidPolicy(format!(
                "duplicate seccomp rule for {}",
                rule.name
            )));
        }
        seen.push(nr);
        let block = emit_block(&rule, action);
        let skip = u8::try_from(block.len())
            .map_err(|_| JailError::InvalidPolicy(format!("rule for {} is too long", rule.name)))?;
        program.push(jump(BPF_JMP_JEQ_K, nr, 0, skip));
        program.extend(block);
    }
    program.push(stmt(BPF_RET_K, violation_ret(action)));
    if program.len() > BPF_MAXINSNS {
        return Err(JailError::ProgramTooLarge(program.len()));
    }
    Ok(program)
}

/// The data the kernel passes to a seccomp filter (`struct seccomp_data`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeccompData {
    /// System call number.
    pub nr: i32,
    /// `AUDIT_ARCH_*` value.
    pub arch: u32,
    /// Instruction pointer.
    pub instruction_pointer: u64,
    /// The six raw arguments.
    pub args: [u64; 6],
}

impl SeccompData {
    fn word(&self, offset: u32) -> Option<u32> {
        let mut bytes = [0u8; 64];
        bytes[0..4].copy_from_slice(&self.nr.to_le_bytes());
        bytes[4..8].copy_from_slice(&self.arch.to_le_bytes());
        bytes[8..16].copy_from_slice(&self.instruction_pointer.to_le_bytes());
        for (i, arg) in self.args.iter().enumerate() {
            bytes[16 + 8 * i..24 + 8 * i].copy_from_slice(&arg.to_le_bytes());
        }
        let start = usize::try_from(offset).ok()?;
        if start % 4 != 0 {
            return None;
        }
        let word = bytes.get(start..start.checked_add(4)?)?;
        Some(u32::from_le_bytes([word[0], word[1], word[2], word[3]]))
    }
}

/// A reference interpreter for the subset of classic BPF this crate emits.
///
/// It is used by the unit tests and can be used by auditors to check a
/// program on any host. Returns `None` for malformed programs (bad jump,
/// unknown opcode, unaligned load, or falling off the end).
pub fn evaluate(program: &[SockFilter], data: &SeccompData) -> Option<u32> {
    let mut pc = 0usize;
    let mut acc = 0u32;
    // Classic BPF only jumps forward, so at most `len` steps are possible.
    for _ in 0..=program.len() {
        let insn = program.get(pc)?;
        match insn.code {
            BPF_LD_W_ABS => {
                acc = data.word(insn.k)?;
                pc += 1;
            }
            BPF_ALU_AND_K => {
                acc &= insn.k;
                pc += 1;
            }
            BPF_JMP_JEQ_K | BPF_JMP_JGE_K => {
                let taken = if insn.code == BPF_JMP_JEQ_K {
                    acc == insn.k
                } else {
                    acc >= insn.k
                };
                let offset = if taken { insn.jt } else { insn.jf };
                pc = pc.checked_add(1)?.checked_add(usize::from(offset))?;
            }
            BPF_RET_K => return Some(insn.k),
            _ => return None,
        }
    }
    None
}
