#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <sched.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>

/* After a chroot (as sandboxes and Chrome renderers do), memfds still become host objects. */
int main(int argc, char **argv) {
    if (argc != 2) return 64;
    int rc = unshare(CLONE_NEWUSER);
    printf("unshare=%s\n", rc == 0 ? "ok" : strerrorname_np(errno));
    rc = chroot(argv[1]);
    printf("chroot=%s\n", rc == 0 ? "ok" : strerrorname_np(errno));
    if (chdir("/") != 0) return 70;
    int fd = memfd_create("after-chroot", MFD_CLOEXEC);
    printf("memfd=%s\n", fd >= 0 ? "ok" : strerrorname_np(errno));
    if (fd < 0) return 0;
    printf("write=%zd\n", write(fd, "jailed", 6));
    char buf[8] = {0};
    printf("pread=%zd %s\n", pread(fd, buf, 6, 0), buf);
    printf("cloexec=%d\n", (fcntl(fd, F_GETFD) & FD_CLOEXEC) != 0);
    return 0;
}
