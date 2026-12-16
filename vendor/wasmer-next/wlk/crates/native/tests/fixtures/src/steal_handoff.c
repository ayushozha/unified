#define _GNU_SOURCE
#include <poll.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>

/* A guest that finds the supervisor's helper socket in /proc/net/unix and connects to it must
 * neither receive another task's host objects nor stall their handoff. */
static int helper_address(struct sockaddr_un *address, socklen_t *len) {
    FILE *table = fopen("/proc/net/unix", "re");
    if (!table) return -1;
    char line[512];
    int found = -1;
    while (fgets(line, sizeof(line), table)) {
        char *at = strchr(line, '@');
        if (!at) continue;
        at[strcspn(at, "\n")] = 0;
        memset(address, 0, sizeof(*address));
        address->sun_family = AF_UNIX;
        size_t name = strlen(at + 1);
        memcpy(address->sun_path + 1, at + 1, name);
        *len = (socklen_t)(sizeof(sa_family_t) + 1 + name);
        found = 0;
        break;
    }
    fclose(table);
    return found;
}

int main(void) {
    int report[2], done[2];
    if (pipe(report) != 0 || pipe(done) != 0) return 70;
    pid_t thief = fork();
    if (thief == 0) {
        struct sockaddr_un address;
        socklen_t len;
        int stolen = 0, connected = 0;
        if (helper_address(&address, &len) == 0) {
            struct pollfd finished = {done[0], POLLIN, 0};
            for (int i = 0; i < 60 && !stolen && poll(&finished, 1, 0) == 0; ++i) {
                int fd = socket(AF_UNIX, SOCK_STREAM, 0);
                if (connect(fd, (struct sockaddr *)&address, len) == 0) {
                    connected = 1;
                    struct pollfd p = {fd, POLLIN, 0};
                    if (poll(&p, 1, 20) > 0) {
                        char byte, control[64];
                        struct iovec iov = {&byte, 1};
                        struct msghdr msg = {0};
                        msg.msg_iov = &iov;
                        msg.msg_iovlen = 1;
                        msg.msg_control = control;
                        msg.msg_controllen = sizeof(control);
                        if (recvmsg(fd, &msg, MSG_DONTWAIT) > 0 && CMSG_FIRSTHDR(&msg)) stolen = 1;
                    }
                }
                close(fd);
            }
        }
        char result[2] = {(char)('0' + connected), (char)('0' + stolen)};
        if (write(report[1], result, 2) != 2) _exit(2);
        _exit(0);
    }
    int made = 0;
    for (int i = 0; i < 40; ++i) {
        int fd = memfd_create("victim", MFD_CLOEXEC);
        if (fd >= 0) made++;
        close(fd);
        usleep(2000);
    }
    if (write(done[1], "d", 1) != 1) return 72;
    char result[2] = {'?', '?'};
    if (read(report[0], result, 2) != 2) return 71;
    waitpid(thief, NULL, 0);
    printf("memfds=%d thief-connected=%c stolen=%c\n", made, result[0], result[1]);
    return 0;
}
