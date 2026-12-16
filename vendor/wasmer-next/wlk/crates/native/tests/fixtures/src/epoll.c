#include "syscalls.h"

#define SYS_epoll_wait 232
#define SYS_epoll_ctl 233
#define SYS_epoll_pwait 281
#define SYS_epoll_create1 291
#define SYS_pipe2 293
#define SYS_epoll_pwait2 441
#define SYS_timerfd_create 283
#define SYS_timerfd_settime 286
#define SYS_timerfd_gettime 287
#define SYS_eventfd2 290
#define EFD_NONBLOCK 04000
#define CLOCK_MONOTONIC 1
#define EPOLL_CTL_ADD 1
#define EPOLL_CTL_DEL 2
#define EPOLL_CTL_MOD 3
#define EPOLLIN 0x1
#define EPOLLOUT 0x4
#define EPOLLET (1u << 31)

struct epoll_event {
    unsigned int events;
    unsigned long data;
} __attribute__((packed));

struct timespec {
    long sec;
    long nsec;
};

struct itimerspec {
    struct timespec interval;
    struct timespec value;
};

static void report(const char *label, isize value) {
    put_str(label);
    put_str("=");
    put_num(value);
    put_str("\n");
}

int wlk_main(long *stack) {
    (void)stack;
    int a[2], b[2];
    if (syscall2(SYS_pipe2, (isize)a, 0) != 0) return 70;
    if (syscall2(SYS_pipe2, (isize)b, 0) != 0) return 71;
    isize ep = syscall1(SYS_epoll_create1, 0);
    if (ep < 0) return 72;

    struct epoll_event add = {EPOLLIN | EPOLLET, 0x1122334455667788UL};
    report("ctl-add", syscall4(SYS_epoll_ctl, ep, EPOLL_CTL_ADD, a[0], (isize)&add));
    struct epoll_event other = {EPOLLIN, 0xfeedfaceUL};
    report("ctl-add-second", syscall4(SYS_epoll_ctl, ep, EPOLL_CTL_ADD, b[0], (isize)&other));
    report("ctl-add-again", syscall4(SYS_epoll_ctl, ep, EPOLL_CTL_ADD, a[0], (isize)&add));

    struct epoll_event out[4];
    report("wait-empty", syscall4(SYS_epoll_wait, ep, (isize)out, 4, 0));

    if (syscall3(SYS_write, a[1], (isize)"xy", 2) != 2) return 73;
    for (int i = 0; i < 4; ++i) out[i].data = 0;
    report("wait-ready", syscall4(SYS_epoll_wait, ep, (isize)out, 4, 100));
    report("event-in", out[0].events == EPOLLIN);
    report("data-roundtrip", out[0].data == 0x1122334455667788UL);
    report("wait-edge-quiet", syscall4(SYS_epoll_wait, ep, (isize)out, 4, 0));

    if (syscall3(SYS_write, b[1], (isize)"z", 1) != 1) return 74;
    if (syscall3(SYS_write, a[1], (isize)"w", 1) != 1) return 75;
    struct timespec zero = {0, 0};
    isize both = syscall6(SYS_epoll_pwait2, ep, (isize)out, 4, (isize)&zero, 0, 8);
    report("pwait2-both", both);
    int seen = 0;
    for (int i = 0; i < both && i < 4; ++i) {
        if (out[i].data == 0x1122334455667788UL) seen |= 1;
        if (out[i].data == 0xfeedfaceUL) seen |= 2;
    }
    report("pwait2-data", seen);

    struct epoll_event mod = {EPOLLOUT, 42};
    report("ctl-mod-to-write-end", syscall4(SYS_epoll_ctl, ep, EPOLL_CTL_MOD, a[0], (isize)&mod));
    report("ctl-del", syscall4(SYS_epoll_ctl, ep, EPOLL_CTL_DEL, b[0], 0));
    report("pwait-after-del", syscall6(SYS_epoll_pwait, ep, (isize)out, 4, 0, 0, 8));
    report("wait-einval", syscall4(SYS_epoll_wait, ep, (isize)out, 0, 0));
    report("wait-ebadf", syscall4(SYS_epoll_wait, 99, (isize)out, 4, 0));

    /* A ready edge-triggered event survives a wait whose event array faults. */
    if (syscall3(SYS_write, a[1], (isize)"e", 1) != 1) return 78;
    struct epoll_event edge = {EPOLLIN | EPOLLET, 5};
    report("ctl-mod-edge", syscall4(SYS_epoll_ctl, ep, EPOLL_CTL_MOD, a[0], (isize)&edge));
    report("wait-efault", syscall4(SYS_epoll_wait, ep, 8, 4, 0));
    report("wait-after-efault", syscall4(SYS_epoll_wait, ep, (isize)out, 4, 0));
    report("wait-after-efault-data", out[0].data);
    report("ctl-del-edge", syscall4(SYS_epoll_ctl, ep, EPOLL_CTL_DEL, a[0], 0));

    isize efd = syscall2(SYS_eventfd2, 0, EFD_NONBLOCK);
    if (efd < 0) return 76;
    unsigned long count = 0;
    report("eventfd-empty-read", syscall3(SYS_read, efd, (isize)&count, 8));
    struct epoll_event evin = {EPOLLIN, 7};
    report("ctl-add-eventfd", syscall4(SYS_epoll_ctl, ep, EPOLL_CTL_ADD, efd, (isize)&evin));
    count = 3;
    report("eventfd-write", syscall3(SYS_write, efd, (isize)&count, 8));
    report("wait-eventfd", syscall4(SYS_epoll_wait, ep, (isize)out, 4, 100));
    report("wait-eventfd-data", out[0].data);
    count = 0;
    report("eventfd-read", syscall3(SYS_read, efd, (isize)&count, 8));
    report("eventfd-count", count);

    isize tfd = syscall2(SYS_timerfd_create, CLOCK_MONOTONIC, 0);
    if (tfd < 0) return 77;
    struct itimerspec arm = {{0, 0}, {0, 200000000}};
    struct itimerspec old = {{1, 1}, {1, 1}};
    report("timerfd-settime", syscall4(SYS_timerfd_settime, tfd, 0, (isize)&arm, (isize)&old));
    report("timerfd-old-disarmed", old.value.sec == 0 && old.value.nsec == 0);
    struct itimerspec now;
    report("timerfd-gettime", syscall2(SYS_timerfd_gettime, tfd, (isize)&now));
    report("timerfd-armed", now.value.sec == 0 && now.value.nsec > 0 && now.value.nsec <= 200000000);
    struct epoll_event evt = {EPOLLIN, 8};
    report("ctl-add-timerfd", syscall4(SYS_epoll_ctl, ep, EPOLL_CTL_ADD, tfd, (isize)&evt));
    report("wait-timerfd", syscall4(SYS_epoll_wait, ep, (isize)out, 4, 2000));
    report("wait-timerfd-data", out[0].data);
    unsigned long expirations = 0;
    report("timerfd-read", syscall3(SYS_read, tfd, (isize)&expirations, 8));
    report("timerfd-expirations", expirations);
    return 0;
}
