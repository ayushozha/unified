#define _GNU_SOURCE
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

/* Connects to each path; on the first that connects, checks that the host socket accepts no
 * other destination from the guest. */
static void address_of(const char *path, struct sockaddr_un *address) {
    memset(address, 0, sizeof(*address));
    address->sun_family = AF_UNIX;
    strncpy(address->sun_path, path, sizeof(address->sun_path) - 1);
}

int main(int argc, char **argv) {
    if (argc < 3) return 64;
    const char *other = argv[1];
    struct sockaddr_un elsewhere;
    address_of(other, &elsewhere);
    for (int i = 2; i < argc; ++i) {
        int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
        struct sockaddr_un address;
        address_of(argv[i], &address);
        errno = 0;
        int rc = connect(fd, (struct sockaddr *)&address, sizeof(address));
        printf("connect-%d=%s\n", i - 2, rc == 0 ? "ok" : strerrorname_np(errno));
        if (rc == 0) {
            errno = 0;
            rc = connect(fd, (struct sockaddr *)&elsewhere, sizeof(elsewhere));
            printf("reconnect=%d %s\n", rc, strerrorname_np(errno));
            errno = 0;
            ssize_t sent = sendto(fd, "x", 1, 0, (struct sockaddr *)&elsewhere, sizeof(elsewhere));
            printf("sendto-address=%zd %s\n", sent, strerrorname_np(errno));
            struct iovec iov = {"x", 1};
            struct msghdr msg = {0};
            msg.msg_name = &elsewhere;
            msg.msg_namelen = sizeof(elsewhere);
            msg.msg_iov = &iov;
            msg.msg_iovlen = 1;
            errno = 0;
            sent = sendmsg(fd, &msg, 0);
            printf("sendmsg-name=%zd %s\n", sent, strerrorname_np(errno));
        }
        close(fd);
    }
    return 0;
}
