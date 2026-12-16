#define _GNU_SOURCE
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

static int connect_to(const char *path) {
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    strncpy(address.sun_path, path, sizeof(address.sun_path) - 1);
    if (connect(fd, (struct sockaddr *)&address, sizeof(address)) != 0) {
        int error = errno;
        close(fd);
        errno = error;
        return -1;
    }
    return fd;
}

int main(int argc, char **argv) {
    if (argc != 3) return 64;
    errno = 0;
    int refused = connect_to(argv[2]);
    printf("not-allowlisted=%d %s\n", refused, errno == ECONNREFUSED ? "ECONNREFUSED" : "other");

    int fd = connect_to(argv[1]);
    printf("connect=%s\n", fd >= 0 ? "ok" : strerror(errno));
    struct stat st;
    fstat(fd, &st);
    printf("is-socket=%d\n", S_ISSOCK(st.st_mode));

    printf("write=%zd\n", write(fd, "ping", 4));
    char buf[16] = {0};
    printf("read=%zd %s\n", read(fd, buf, sizeof(buf) - 1), buf);

    /* The echo server answers the next message late: a blocking read waits for it. */
    printf("send=%zd\n", send(fd, "late", 4, 0));
    memset(buf, 0, sizeof(buf));
    printf("blocking-recv=%zd %s\n", recv(fd, buf, sizeof(buf) - 1, 0), buf);

    int efd = eventfd(0, EFD_NONBLOCK);
    int ep = epoll_create1(0);
    struct epoll_event a = {EPOLLIN, {.u32 = 1}}, b = {EPOLLIN, {.u32 = 2}};
    epoll_ctl(ep, EPOLL_CTL_ADD, fd, &a);
    epoll_ctl(ep, EPOLL_CTL_ADD, efd, &b);
    uint64_t one = 1;
    if (write(efd, &one, 8) != 8) return 70;
    struct epoll_event out[2];
    int n = epoll_wait(ep, out, 2, 1000);
    printf("epoll-eventfd=%d tag=%u\n", n, n > 0 ? out[0].data.u32 : 0);
    if (read(efd, &one, 8) != 8) return 71;
    send(fd, "poke", 4, 0);
    n = epoll_wait(ep, out, 2, 2000);
    printf("epoll-socket=%d tag=%u\n", n, n > 0 ? out[0].data.u32 : 0);
    memset(buf, 0, sizeof(buf));
    printf("read-after-epoll=%zd %s\n", read(fd, buf, sizeof(buf) - 1), buf);

    shutdown(fd, SHUT_WR);
    printf("eof=%zd\n", read(fd, buf, sizeof(buf)));
    int copy = dup(fd);
    close(fd);
    errno = 0;
    printf("dup-closed-peer=%zd\n", send(copy, "x", 1, MSG_NOSIGNAL));
    return 0;
}
