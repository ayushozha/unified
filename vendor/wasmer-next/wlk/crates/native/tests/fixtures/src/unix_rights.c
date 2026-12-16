#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <unistd.h>

static int send_fds(int sock, const int *fds, int count, const char *payload) {
    char control[CMSG_SPACE(sizeof(int) * 4)];
    memset(control, 0, sizeof(control));
    struct iovec iov = {(void *)payload, strlen(payload)};
    struct msghdr msg = {0};
    msg.msg_iov = &iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control;
    msg.msg_controllen = CMSG_SPACE(sizeof(int) * count);
    struct cmsghdr *cmsg = CMSG_FIRSTHDR(&msg);
    cmsg->cmsg_level = SOL_SOCKET;
    cmsg->cmsg_type = SCM_RIGHTS;
    cmsg->cmsg_len = CMSG_LEN(sizeof(int) * count);
    memcpy(CMSG_DATA(cmsg), fds, sizeof(int) * count);
    return (int)sendmsg(sock, &msg, 0);
}

/* Receives into a control buffer with room for `room` descriptors. */
static int recv_fds(int sock, int *fds, int room, int *flags, char *data, size_t len) {
    char control[CMSG_SPACE(sizeof(int) * 4)];
    struct iovec iov = {data, len};
    struct msghdr msg = {0};
    msg.msg_iov = &iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control;
    msg.msg_controllen = CMSG_SPACE(sizeof(int) * room);
    int got = (int)recvmsg(sock, &msg, MSG_CMSG_CLOEXEC);
    *flags = msg.msg_flags;
    int count = 0;
    for (struct cmsghdr *cmsg = CMSG_FIRSTHDR(&msg); cmsg; cmsg = CMSG_NXTHDR(&msg, cmsg)) {
        if (cmsg->cmsg_level == SOL_SOCKET && cmsg->cmsg_type == SCM_RIGHTS) {
            int n = (int)((cmsg->cmsg_len - CMSG_LEN(0)) / sizeof(int));
            memcpy(fds + count, CMSG_DATA(cmsg), sizeof(int) * n);
            count += n;
        }
    }
    return got < 0 ? got : count;
}

int main(void) {
    int pair[2], pipefd[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, pair) != 0 || pipe(pipefd) != 0) return 70;

    printf("sendmsg=%d\n", send_fds(pair[0], &pipefd[0], 1, "hi"));
    close(pipefd[0]);
    int fds[4] = {-1, -1, -1, -1}, flags = 0;
    char data[8] = {0};
    int count = recv_fds(pair[1], fds, 1, &flags, data, sizeof(data));
    printf("recvmsg-fds=%d data=%s ctrunc=%d\n", count, data, (flags & MSG_CTRUNC) != 0);
    printf("cloexec=%d\n", (fcntl(fds[0], F_GETFD) & FD_CLOEXEC) != 0);
    if (write(pipefd[1], "through", 7) != 7) return 71;
    char buf[8] = {0};
    printf("read-through=%zd %s\n", read(fds[0], buf, 7), buf);

    /* CMSG_SPACE(sizeof(int)) has room for two descriptors on x86_64, so the third is cut. */
    int three[3] = {pipefd[1], fds[0], pair[0]};
    printf("sendmsg-three=%d\n", send_fds(pair[0], three, 3, "x"));
    int more[4] = {-1, -1, -1, -1};
    count = recv_fds(pair[1], more, 1, &flags, data, sizeof(data));
    printf("recvmsg-truncated=%d ctrunc=%d\n", count, (flags & MSG_CTRUNC) != 0);

    int dgram[2];
    if (socketpair(AF_UNIX, SOCK_DGRAM, 0, dgram) != 0) return 72;
    struct iovec out[2] = {{"one", 3}, {"three", 5}};
    struct mmsghdr send[2];
    memset(send, 0, sizeof(send));
    for (int i = 0; i < 2; ++i) {
        send[i].msg_hdr.msg_iov = &out[i];
        send[i].msg_hdr.msg_iovlen = 1;
    }
    int sent = sendmmsg(dgram[0], send, 2, 0);
    printf("sendmmsg=%d lens=%u,%u\n", sent, send[0].msg_len, send[1].msg_len);
    char in0[8] = {0}, in1[8] = {0};
    struct iovec in[2] = {{in0, sizeof(in0)}, {in1, sizeof(in1)}};
    struct mmsghdr recv[2];
    memset(recv, 0, sizeof(recv));
    for (int i = 0; i < 2; ++i) {
        recv[i].msg_hdr.msg_iov = &in[i];
        recv[i].msg_hdr.msg_iovlen = 1;
    }
    int got = recvmmsg(dgram[1], recv, 2, MSG_DONTWAIT, NULL);
    printf("recvmmsg=%d lens=%u,%u data=%s,%s\n", got, recv[0].msg_len, recv[1].msg_len, in0, in1);

    /* With credentials first, the descriptors that do not fit are cut and never installed. */
    int on = 1;
    setsockopt(pair[1], SOL_SOCKET, SO_PASSCRED, &on, sizeof(on));
    int three_more[3] = {pipefd[1], pipefd[1], pipefd[1]};
    send_fds(pair[0], three_more, 3, "c");
    char cred_control[CMSG_SPACE(sizeof(struct ucred)) + CMSG_SPACE(sizeof(int))];
    char c;
    struct iovec cred_iov = {&c, 1};
    struct msghdr cred_msg = {0};
    cred_msg.msg_iov = &cred_iov;
    cred_msg.msg_iovlen = 1;
    cred_msg.msg_control = cred_control;
    cred_msg.msg_controllen = sizeof(cred_control);
    recvmsg(pair[1], &cred_msg, 0);
    int creds = 0, kept = 0, last = -1;
    for (struct cmsghdr *cmsg = CMSG_FIRSTHDR(&cred_msg); cmsg; cmsg = CMSG_NXTHDR(&cred_msg, cmsg)) {
        if (cmsg->cmsg_type == SCM_CREDENTIALS) creds++;
        if (cmsg->cmsg_type == SCM_RIGHTS) {
            kept = (int)((cmsg->cmsg_len - CMSG_LEN(0)) / sizeof(int));
            memcpy(&last, CMSG_DATA(cmsg) + (kept - 1) * sizeof(int), sizeof(int));
        }
    }
    printf("creds=%d kept=%d ctrunc=%d next-closed=%d\n", creds, kept,
           (cred_msg.msg_flags & MSG_CTRUNC) != 0, fcntl(last + 1, F_GETFD) < 0);

    /* Linux cuts a long msg_namelen to sockaddr_storage and rejects a negative one. */
    struct sockaddr_storage names[2];
    memset(names, 0, sizeof(names));
    struct iovec one = {"n", 1};
    struct msghdr named = {0};
    named.msg_name = names;
    named.msg_iov = &one;
    named.msg_iovlen = 1;
    named.msg_namelen = 200;
    errno = 0;
    got = (int)recvmsg(dgram[1], &named, MSG_DONTWAIT);
    printf("recvmsg-long-namelen=%d %s\n", got, errno == EAGAIN ? "EAGAIN" : "other");
    named.msg_namelen = (socklen_t)-1;
    errno = 0;
    got = (int)sendmsg(dgram[0], &named, 0);
    printf("sendmsg-negative-namelen=%d %s\n", got, errno == EINVAL ? "EINVAL" : "other");
    return 0;
}
