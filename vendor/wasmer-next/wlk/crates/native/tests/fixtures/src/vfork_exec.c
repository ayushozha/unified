#include "syscalls.h"

#define SYS_vfork 58
#define SYS_execve 59
#define SYS_exit 60
#define SYS_wait4 61

/* vfork shares memory, so the parent reads what the child stored before it exited. */
static volatile long child_saw;

static void report(const char *label, isize value) {
    put_str(label);
    put_str("=");
    put_num(value);
    put_str("\n");
}

static int wait_status(isize pid) {
    int status = -1;
    if (syscall4(SYS_wait4, pid, (isize)&status, 0, 0) != pid) return -1;
    return status;
}

int wlk_main(long *stack) {
    long argc = stack[0];
    char **argv = (char **)&stack[1];
    char **envp = &argv[argc + 1];
    if (argc == 2) return 5; /* the exec'd child */

    /* Linux preserves every register but rax, rcx and r11 across a syscall. */
    register long rdi __asm__("rdi") = 0x1111;
    register long rsi __asm__("rsi") = 0x2222;
    register long rdx __asm__("rdx") = 0x3333;
    isize pid;
    __asm__ volatile("syscall"
                     : "=a"(pid), "+r"(rdi), "+r"(rsi), "+r"(rdx)
                     : "0"((isize)SYS_vfork)
                     : "rcx", "r11", "memory");
    if (pid == 0) {
        child_saw = rdi == 0x1111 && rsi == 0x2222 && rdx == 0x3333 ? 1 : 2;
        syscall1(SYS_exit, 7);
    }
    long parent_ok = rdi == 0x1111 && rsi == 0x2222 && rdx == 0x3333;
    report("vfork-pid-positive", pid > 0);
    report("parent-registers", parent_ok);
    report("child-registers-shared", child_saw);
    report("exit-status", wait_status(pid) >> 8);

    pid = syscall0(SYS_vfork);
    if (pid == 0) {
        char *child_argv[] = {argv[0], "child", 0};
        syscall3(SYS_execve, (isize)argv[0], (isize)child_argv, (isize)envp);
        syscall1(SYS_exit, 99);
    }
    report("exec-status", wait_status(pid) >> 8);
    return 0;
}
