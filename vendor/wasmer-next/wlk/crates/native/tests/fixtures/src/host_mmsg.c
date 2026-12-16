#define _GNU_SOURCE
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

/* sendmmsg and recvmmsg on a host SOCK_SEQPACKET socket, whose server answers each message
 * with its upper-case copy. */
int main(int argc, char **argv) {
    if (argc < 2) return 64;
    int fd = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    strncpy(address.sun_path, argv[1], sizeof(address.sun_path) - 1);
    if (connect(fd, (struct sockaddr *)&address, sizeof(address)) != 0) return 65;

    struct iovec out[2] = {{"one", 3}, {"three", 5}};
    struct mmsghdr send[2];
    memset(send, 0, sizeof(send));
    for (int i = 0; i < 2; ++i) {
        send[i].msg_hdr.msg_iov = &out[i];
        send[i].msg_hdr.msg_iovlen = 1;
    }
    int sent = sendmmsg(fd, send, 2, 0);
    printf("sendmmsg=%d len=%u,%u\n", sent, send[0].msg_len, send[1].msg_len);

    char buf[3][16];
    memset(buf, 0, sizeof(buf));
    struct iovec in[3] = {{buf[0], 15}, {buf[1], 15}, {buf[2], 15}};
    struct mmsghdr recv[3];
    memset(recv, 0, sizeof(recv));
    for (int i = 0; i < 3; ++i) {
        recv[i].msg_hdr.msg_iov = &in[i];
        recv[i].msg_hdr.msg_iovlen = 1;
    }
    /* Both answers are queued by now. An expired timeout ends the batch after one message. */
    usleep(200000);
    struct timespec expired = {0, 0};
    int got = recvmmsg(fd, recv, 3, 0, &expired);
    printf("recvmmsg-timeout=%d %s/%u left=%lld\n", got, buf[0], recv[0].msg_len,
           (long long)(expired.tv_sec + expired.tv_nsec));
    /* MSG_WAITFORONE then takes what is there. */
    got = recvmmsg(fd, &recv[1], 2, MSG_WAITFORONE, NULL);
    printf("recvmmsg=%d %s/%u\n", got, buf[1], recv[1].msg_len);
    errno = 0;
    got = recvmmsg(fd, recv, 1, MSG_DONTWAIT, NULL);
    printf("recvmmsg-empty=%d %s\n", got, errno == EAGAIN ? "EAGAIN" : "other");
    close(fd);
    return 0;
}
