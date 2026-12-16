#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <unistd.h>

/* A guest pipe (a host pipe behind WLK) is a FIFO without a position. */
int main(void) {
    int fds[2];
    if (pipe(fds) != 0) return 70;
    struct stat st;
    fstat(fds[0], &st);
    printf("fstat-fifo=%d\n", S_ISFIFO(st.st_mode));
    struct statx stx;
    statx(fds[1], "", AT_EMPTY_PATH, STATX_TYPE, &stx);
    printf("statx-fifo=%d\n", S_ISFIFO(stx.stx_mode));
    errno = 0;
    off_t pos = lseek(fds[0], 0, SEEK_CUR);
    printf("lseek=%lld %s\n", (long long)pos, strerrorname_np(errno));
    char buf[8];
    errno = 0;
    ssize_t got = pread(fds[0], buf, 1, 0);
    printf("pread=%zd %s\n", got, strerrorname_np(errno));
    errno = 0;
    got = pwrite(fds[1], "x", 1, 0);
    printf("pwrite=%zd %s\n", got, strerrorname_np(errno));
    int size = fcntl(fds[0], F_GETPIPE_SZ);
    printf("pipe-size=%s\n", size > 0 ? "ok" : strerrorname_np(errno));
    int grown = fcntl(fds[1], F_SETPIPE_SZ, 131072);
    printf("set-pipe-size=%s\n", grown >= 131072 ? "ok" : strerrorname_np(errno));
    struct iovec iov = {"vec", 3};
    printf("pwritev2-current=%zd\n", pwritev2(fds[1], &iov, 1, -1, 0));
    struct iovec in = {buf, 3};
    printf("preadv2-current=%zd %.3s\n", preadv2(fds[0], &in, 1, -1, 0), buf);
    return 0;
}
