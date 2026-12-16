#define _GNU_SOURCE
#include <errno.h>
#include <signal.h>
#include <time.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

static void on_alarm(int sig) { (void)sig; }

/* Non-blocking connects to a host listener that never accepts end with EAGAIN; a blocking
 * one waits until a signal interrupts it. */
int main(int argc, char **argv) {
    if (argc != 2) return 64;
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    strncpy(address.sun_path, argv[1], sizeof(address.sun_path) - 1);
    int connected = 0, error = 0;
    for (int i = 0; i < 64 && !error; ++i) {
        int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK, 0);
        if (connect(fd, (struct sockaddr *)&address, sizeof(address)) == 0) {
            connected++;
        } else {
            error = errno;
        }
    }
    printf("backlog-full=%s connected=%s\n", strerrorname_np(error), connected > 0 ? "some" : "none");
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_handler = on_alarm;
    sigaction(SIGALRM, &action, NULL);
    struct timespec start, end;
    clock_gettime(CLOCK_MONOTONIC, &start);
    alarm(1);
    int blocking = socket(AF_UNIX, SOCK_STREAM, 0);
    errno = 0;
    int rc = connect(blocking, (struct sockaddr *)&address, sizeof(address));
    clock_gettime(CLOCK_MONOTONIC, &end);
    long waited = (end.tv_sec - start.tv_sec) * 1000 + (end.tv_nsec - start.tv_nsec) / 1000000;
    printf("blocking-connect=%d %s waited=%s\n", rc, strerrorname_np(errno),
           waited >= 900 && waited < 4000 ? "until-signal" : "wrong");
    return 0;
}
