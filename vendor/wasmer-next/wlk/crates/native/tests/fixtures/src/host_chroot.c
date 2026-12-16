#define _GNU_SOURCE
#include <errno.h>
#include <sched.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

/* A chrooted guest names paths below its own root, so the root's allowlisted host socket is
 * not what an absolute path reaches from there. */
int main(int argc, char **argv) {
    if (argc != 3) return 64;
    if (unshare(CLONE_NEWUSER) != 0 || chroot(argv[1]) != 0 || chdir("/") != 0) return 65;
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    strncpy(address.sun_path, argv[2], sizeof(address.sun_path) - 1);
    errno = 0;
    int rc = connect(fd, (struct sockaddr *)&address, sizeof(address));
    printf("chrooted-connect=%s\n", rc == 0 ? "ok" : strerrorname_np(errno));
    return 0;
}
