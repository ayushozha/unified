#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <unistd.h>

/* Plants twins of a passed-through device over and over (each open's first ioctl) while the
 * test sends SIGUSR1 to the native task from outside: a signal that interrupts a plant must
 * neither fail the guest's ioctl nor get lost. */
static volatile sig_atomic_t handled;
static void on_signal(int sig) {
    (void)sig;
    handled++;
}

int main(int argc, char **argv) {
    const char *path = argc > 1 ? argv[1] : "/dev/zero";
    int rounds = argc > 2 ? atoi(argv[2]) : 2000;
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_handler = on_signal;
    action.sa_flags = SA_RESTART;
    sigaction(SIGUSR1, &action, NULL);
    int value;
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    int expected = ioctl(fd, FIONREAD, &value) < 0 ? errno : 0;
    close(fd);
    printf("ready\n");
    fflush(stdout);
    int mismatches = 0;
    for (int round = 0; round < rounds; round++) {
        fd = open(path, O_RDONLY | O_CLOEXEC);
        if (fd < 0) {
            mismatches++;
            continue;
        }
        int got = ioctl(fd, FIONREAD, &value) < 0 ? errno : 0;
        if (got != expected) {
            if (mismatches == 0) fprintf(stderr, "ioctl errno %d, expected %d\n", got, expected);
            mismatches++;
        }
        close(fd);
    }
    printf("done mismatches=%d handled=%d\n", mismatches, (int)handled);
    fflush(stdout);
    return 0;
}
