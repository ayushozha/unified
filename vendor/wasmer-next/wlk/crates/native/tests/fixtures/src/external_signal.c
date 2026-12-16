#define _GNU_SOURCE
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

/* Waits in WLK calls while the test signals the supervisor and the native task from outside. */
static volatile sig_atomic_t got[65];
static void on_signal(int sig) { got[sig]++; }

static void handle(int sig) {
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_handler = on_signal;
    sigaction(sig, &action, NULL);
}

static void announce(const char *stage) {
    printf("%s\n", stage);
    fflush(stdout);
}

int main(void) {
    int fds[2];
    if (pipe(fds) != 0) return 70;
    char byte;
    handle(SIGTERM);
    handle(SIGINT);
    handle(SIGUSR1);

    announce("ready-term");
    ssize_t rc = read(fds[0], &byte, 1);
    printf("term-read-eintr=%d handled=%d\n", rc < 0 && errno == EINTR, got[SIGTERM]);

    announce("ready-int");
    int paused = pause();
    printf("int-pause-eintr=%d handled=%d\n", paused < 0 && errno == EINTR, got[SIGINT]);

    announce("ready-usr1");
    rc = read(fds[0], &byte, 1);
    printf("usr1-read-eintr=%d handled=%d\n", rc < 0 && errno == EINTR, got[SIGUSR1]);

    /* A real-time signal queues, so a second delivery would run the handler twice. */
    handle(SIGRTMIN);
    announce("ready-rt");
    rc = read(fds[0], &byte, 1);
    usleep(100000);
    printf("rt-read-eintr=%d handled=%d\n", rc < 0 && errno == EINTR, got[SIGRTMIN]);
    fflush(stdout);

    /* Once the root process is gone, its remaining child still gets the supervisor's signals. */
    int ready[2];
    if (pipe(ready) != 0) return 71;
    if (fork() == 0) {
        got[SIGTERM] = 0;
        announce("child-ready");
        if (write(ready[1], "r", 1) != 1) _exit(72);
        pause();
        printf("child-term=%d\n", got[SIGTERM]);
        fflush(stdout);
        _exit(0);
    }
    if (read(ready[0], &byte, 1) != 1) return 73;
    return 0;
}
