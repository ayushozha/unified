#include "syscalls.h"

#define SYS_poll 7
#define SYS_select 23
#define SYS_pselect6 270
#define SYS_ppoll 271
#define SYS_pipe2 293
#define POLLIN 0x1
#define POLLOUT 0x4
#define POLLNVAL 0x20

struct pollfd {
    int fd;
    short events;
    short revents;
};

struct timespec {
    long sec;
    long nsec;
};

struct timeval {
    long sec;
    long usec;
};

static void report(const char *label, isize value) {
    put_str(label);
    put_str("=");
    put_num(value);
    put_str("\n");
}

int wlk_main(long *stack) {
    (void)stack;
    int fds[2];
    if (syscall2(SYS_pipe2, (isize)fds, 0) != 0) return 70;

    struct pollfd set[3] = {
        {fds[0], POLLIN, 0},
        {-1, POLLIN, 0x7f},
        {fds[1], POLLOUT, 0},
    };
    report("poll-empty", syscall3(SYS_poll, (isize)set, 1, 0));
    report("poll-write-end", syscall3(SYS_poll, (isize)&set[2], 1, 0));
    report("poll-write-revents", set[2].revents);

    if (syscall3(SYS_write, fds[1], (isize)"x", 1) != 1) return 71;
    report("poll-ready", syscall3(SYS_poll, (isize)set, 2, 100));
    report("poll-read-revents", set[0].revents);
    report("poll-negative-revents", set[1].revents);

    struct pollfd closed = {99, POLLIN, 0};
    report("poll-nval", syscall3(SYS_poll, (isize)&closed, 1, 0));
    report("poll-nval-revents", closed.revents == POLLNVAL);

    struct timespec zero = {0, 0};
    set[0].revents = 0;
    report("ppoll-ready", syscall4(SYS_ppoll, (isize)set, 1, (isize)&zero, 0));
    report("ppoll-read-revents", set[0].revents);

    unsigned long readable[16] = {0};
    readable[0] = 1UL << fds[0];
    struct timeval tv = {1, 0};
    report("select-ready", syscall6(SYS_select, fds[0] + 1, (isize)readable, 0, 0, (isize)&tv, 0));
    report("select-bit", (readable[0] >> fds[0]) & 1);

    char byte;
    if (syscall3(SYS_read, fds[0], (isize)&byte, 1) != 1) return 72;
    readable[0] = 1UL << fds[0];
    struct timeval quick = {0, 1000};
    report("select-timeout", syscall6(SYS_select, fds[0] + 1, (isize)readable, 0, 0, (isize)&quick, 0));
    report("select-cleared", readable[0]);

    unsigned long writable[16] = {0};
    writable[0] = 1UL << fds[1];
    struct timespec ts = {0, 0};
    report("pselect6-writable", syscall6(SYS_pselect6, fds[1] + 1, 0, (isize)writable, 0, (isize)&ts, 0));
    struct timeval bad = {-1, 0};
    report("select-einval", syscall6(SYS_select, 1, 0, 0, 0, (isize)&bad, 0));
    return 0;
}
