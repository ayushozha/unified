#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <poll.h>
#include <signal.h>
#include <sys/epoll.h>
#include <sys/select.h>
#include <stdio.h>
#include <string.h>
#include <sys/time.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static volatile sig_atomic_t usr1, chld, alrm, rt;
static void on_usr1(int sig) { (void)sig; usr1++; }
static void on_alrm(int sig) { (void)sig; alrm++; }
static void on_rt(int sig) { (void)sig; rt++; }

/* The handler's own signal stays blocked while it runs, so its read is not interrupted. */
static int handler_fd = -1;
static volatile sig_atomic_t nested, nested_read;
static void on_usr1_reading(int sig) {
    (void)sig;
    if (nested++ == 0) {
        char byte;
        nested_read = (int)read(handler_fd, &byte, 1);
    }
}

/* A mask change inside a handler ends with it. */
static volatile sig_atomic_t usr2;
static void on_usr2(int sig) { (void)sig; usr2++; }
static void on_usr1_blocking(int sig) {
    (void)sig;
    sigset_t set;
    sigemptyset(&set);
    sigaddset(&set, SIGUSR2);
    sigprocmask(SIG_BLOCK, &set, NULL);
}
static void on_chld(int sig) { (void)sig; chld++; }

static void handle(int sig, void (*handler)(int), int flags) {
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_handler = handler;
    action.sa_flags = flags;
    sigemptyset(&action.sa_mask);
    sigaction(sig, &action, NULL);
}

/* A child that signals its parent after a delay, then optionally writes to `fd`. */
static pid_t signal_later(int sig, int fd) {
    pid_t parent = getpid();
    pid_t child = fork();
    if (child == 0) {
        usleep(50000);
        kill(parent, sig);
        if (fd >= 0) {
            usleep(50000);
            if (write(fd, "r", 1) != 1) _exit(2);
        }
        _exit(0);
    }
    return child;
}

static void reap(pid_t child) {
    int status;
    while (waitpid(child, &status, 0) < 0 && errno == EINTR) {
    }
}

static void *blocked_reader(void *arg) {
    int fd = *(int *)arg;
    char byte;
    ssize_t got = read(fd, &byte, 1);
    return (void *)(long)(got < 0 && errno == EINTR);
}

int main(void) {
    int fds[2];
    char byte;

    handle(SIGUSR1, on_usr1, 0);
    if (pipe(fds) != 0) return 70;
    pid_t child = signal_later(SIGUSR1, -1);
    ssize_t got = read(fds[0], &byte, 1);
    printf("read-eintr=%d handled=%d\n", got < 0 && errno == EINTR, usr1);
    reap(child);

    handle(SIGUSR1, on_usr1, SA_RESTART);
    usr1 = 0;
    child = signal_later(SIGUSR1, fds[1]);
    got = read(fds[0], &byte, 1);
    printf("read-restarted=%zd byte=%c handled=%d\n", got, got == 1 ? byte : '-', usr1);
    reap(child);

    handle(SIGCHLD, on_chld, SA_RESTART);
    child = fork();
    if (child == 0) _exit(3);
    int status = 0;
    while (waitpid(child, &status, 0) < 0 && errno == EINTR) {
    }
    while (!chld) usleep(1000);
    printf("sigchld=%d status=%d\n", chld > 0, WEXITSTATUS(status));
    handle(SIGCHLD, SIG_DFL, 0);

    sigset_t block, old, empty;
    sigemptyset(&block);
    sigaddset(&block, SIGUSR1);
    sigprocmask(SIG_BLOCK, &block, &old);
    usr1 = 0;
    child = signal_later(SIGUSR1, -1);
    sigemptyset(&empty);
    int rc = sigsuspend(&empty);
    sigset_t now;
    sigprocmask(SIG_BLOCK, NULL, &now);
    printf("sigsuspend=%d eintr=%d handled=%d still-blocked=%d\n", rc, errno == EINTR, usr1,
           sigismember(&now, SIGUSR1));
    sigprocmask(SIG_SETMASK, &old, NULL);
    reap(child);

    int tfds[2];
    if (pipe(tfds) != 0) return 71;
    handle(SIGUSR1, on_usr1, 0);
    pthread_t thread;
    pthread_create(&thread, NULL, blocked_reader, &tfds[0]);
    usleep(50000);
    pthread_kill(thread, SIGUSR1);
    void *interrupted;
    pthread_join(thread, &interrupted);
    printf("thread-read-eintr=%ld\n", (long)interrupted);

    int pfds[2];
    if (pipe(pfds) != 0) return 72;
    close(pfds[0]);
    child = fork();
    if (child == 0) {
        if (write(pfds[1], "x", 1) < 0) _exit(9);
        _exit(0);
    }
    waitpid(child, &status, 0);
    printf("sigpipe-default=%d\n", WIFSIGNALED(status) ? WTERMSIG(status) : -1);
    signal(SIGPIPE, SIG_IGN);
    errno = 0;
    got = write(pfds[1], "x", 1);
    printf("sigpipe-ignored=%zd %s\n", got, errno == EPIPE ? "EPIPE" : "other");

    handle(SIGALRM, on_alrm, 0);
    printf("alarm-none=%u\n", alarm(1));
    unsigned left = alarm(0);
    printf("alarm-left=%u\n", left);
    struct itimerval tick = {{0, 0}, {0, 50000}};
    printf("setitimer=%d\n", setitimer(ITIMER_REAL, &tick, NULL));
    struct itimerval current;
    getitimer(ITIMER_REAL, &current);
    printf("getitimer-armed=%d\n", current.it_value.tv_sec == 0 && current.it_value.tv_usec > 0);
    got = read(tfds[0], &byte, 1);
    printf("alarm-read-eintr=%d handled=%d\n", got < 0 && errno == EINTR, alrm);

    handle(SIGRTMIN, on_rt, 0);
    struct sigevent event;
    memset(&event, 0, sizeof(event));
    event.sigev_notify = SIGEV_SIGNAL;
    event.sigev_signo = SIGRTMIN;
    timer_t timer;
    printf("timer-create=%d\n", timer_create(CLOCK_MONOTONIC, &event, &timer));
    struct timespec fire;
    clock_gettime(CLOCK_MONOTONIC, &fire);
    fire.tv_nsec += 50000000;
    if (fire.tv_nsec >= 1000000000) {
        fire.tv_sec++;
        fire.tv_nsec -= 1000000000;
    }
    struct itimerspec spec = {{0, 0}, fire};
    printf("timer-settime-abs=%d\n", timer_settime(timer, TIMER_ABSTIME, &spec, NULL));
    struct itimerspec pending;
    timer_gettime(timer, &pending);
    printf("timer-gettime-armed=%d\n", pending.it_value.tv_sec == 0 && pending.it_value.tv_nsec > 0);
    got = read(tfds[0], &byte, 1);
    printf("timer-read-eintr=%d handled=%d overrun=%d\n", got < 0 && errno == EINTR, rt,
           timer_getoverrun(timer));
    printf("timer-delete=%d\n", timer_delete(timer));
    int hfds[2];
    if (pipe(hfds) != 0) return 73;
    handler_fd = hfds[0];
    handle(SIGUSR1, on_usr1_reading, 0);
    pid_t parent = getpid();
    child = fork();
    if (child == 0) {
        usleep(50000);
        kill(parent, SIGUSR1);
        usleep(50000);
        kill(parent, SIGUSR1);
        usleep(50000);
        if (write(hfds[1], "h", 1) != 1) _exit(2);
        _exit(0);
    }
    while (nested < 2) pause();
    reap(child);
    printf("handler-read=%d handlers=%d\n", nested_read, nested);

    handle(SIGUSR2, on_usr2, 0);
    handle(SIGUSR1, on_usr1_blocking, 0);
    raise(SIGUSR1);
    raise(SIGUSR2);
    printf("mask-restored-after-handler=%d\n", usr2);

    /* An interrupted relative sleep reports the time it had left. */
    handle(SIGUSR1, on_usr1, 0);
    usr1 = 0;
    child = signal_later(SIGUSR1, -1);
    struct timespec nap = {1, 0}, unslept = {0, 0};
    rc = nanosleep(&nap, &unslept);
    long left_ms = unslept.tv_sec * 1000 + unslept.tv_nsec / 1000000;
    printf("nanosleep-eintr=%d handled=%d left=%s\n", rc == -1 && errno == EINTR, usr1,
           left_ms > 500 && left_ms < 1000 ? "ok" : "bad");
    reap(child);

    /* Waits with a temporary mask run their handler under it and restore the old mask. */
    int wfds[2];
    if (pipe(wfds) != 0) return 74;
    int ep = epoll_create1(0);
    struct epoll_event watch = {EPOLLIN, {0}};
    epoll_ctl(ep, EPOLL_CTL_ADD, wfds[0], &watch);
    sigset_t only_usr1, unblock_all;
    sigemptyset(&only_usr1);
    sigaddset(&only_usr1, SIGUSR1);
    sigemptyset(&unblock_all);
    const char *names[] = {"ppoll", "pselect", "epoll-pwait"};
    for (int call = 0; call < 3; ++call) {
        sigprocmask(SIG_BLOCK, &only_usr1, &old);
        usr1 = 0;
        child = signal_later(SIGUSR1, -1);
        struct pollfd pfd = {wfds[0], POLLIN, 0};
        fd_set readable;
        FD_ZERO(&readable);
        FD_SET(wfds[0], &readable);
        struct epoll_event out;
        if (call == 0) rc = ppoll(&pfd, 1, NULL, &unblock_all);
        else if (call == 1) rc = pselect(wfds[0] + 1, &readable, NULL, NULL, NULL, &unblock_all);
        else rc = epoll_pwait(ep, &out, 1, -1, &unblock_all);
        int eintr = rc == -1 && errno == EINTR;
        sigprocmask(SIG_BLOCK, NULL, &now);
        printf("%s-mask-eintr=%d handled=%d still-blocked=%d\n", names[call], eintr, usr1,
               sigismember(&now, SIGUSR1));
        sigprocmask(SIG_SETMASK, &old, NULL);
        reap(child);
    }

    struct itimerval virt = {{0, 0}, {1, 0}};
    errno = 0;
    rc = setitimer(ITIMER_VIRTUAL, &virt, NULL);
    printf("itimer-virtual=%d %s\n", rc, errno == EINVAL ? "EINVAL" : "other");
    fflush(stdout);
    return 0;
}
