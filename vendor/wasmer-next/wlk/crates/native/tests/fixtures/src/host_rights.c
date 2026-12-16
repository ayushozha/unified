#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/eventfd.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

/* Passes memfds both ways across a host socket, as Wayland's wl_shm and keymaps do. */
int main(int argc, char **argv) {
    if (argc != 2) return 64;
    int sock = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    strncpy(address.sun_path, argv[1], sizeof(address.sun_path) - 1);
    if (connect(sock, (struct sockaddr *)&address, sizeof(address)) != 0) return 70;

    int memfd = memfd_create("guest-pool", MFD_CLOEXEC);
    if (ftruncate(memfd, 4096) != 0) return 71;
    char *pool = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, memfd, 0);
    strcpy(pool, "from guest");

    char control[CMSG_SPACE(sizeof(int))];
    memset(control, 0, sizeof(control));
    struct iovec iov = {"m", 1};
    struct msghdr msg = {0};
    msg.msg_iov = &iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control;
    msg.msg_controllen = sizeof(control);
    struct cmsghdr *cmsg = CMSG_FIRSTHDR(&msg);
    cmsg->cmsg_level = SOL_SOCKET;
    cmsg->cmsg_type = SCM_RIGHTS;
    cmsg->cmsg_len = CMSG_LEN(sizeof(int));
    memcpy(CMSG_DATA(cmsg), &memfd, sizeof(int));
    printf("sendmsg=%zd\n", sendmsg(sock, &msg, 0));

    int efd = eventfd(0, 0);
    memcpy(CMSG_DATA(cmsg), &efd, sizeof(int));
    errno = 0;
    ssize_t refused = sendmsg(sock, &msg, 0);
    printf("send-wlk-eventfd=%zd %s\n", refused, errno == EOPNOTSUPP ? "EOPNOTSUPP" : "other");

    /* A clipboard transfer: the host program writes into the guest's pipe. */
    int clip[2];
    if (pipe(clip) != 0) return 72;
    memcpy(CMSG_DATA(cmsg), &clip[1], sizeof(int));
    printf("send-pipe=%zd\n", sendmsg(sock, &msg, 0));
    close(clip[1]);
    char text[16] = {0};
    ssize_t total = 0, n;
    while ((n = read(clip[0], text + total, sizeof(text) - 1 - total)) > 0) total += n;
    printf("clipboard=%zd %s\n", total, text);

    char byte;
    struct iovec in = {&byte, 1};
    struct msghdr reply = {0};
    char reply_control[CMSG_SPACE(sizeof(int))];
    reply.msg_iov = &in;
    reply.msg_iovlen = 1;
    reply.msg_control = reply_control;
    reply.msg_controllen = sizeof(reply_control);
    ssize_t got = recvmsg(sock, &reply, MSG_CMSG_CLOEXEC);
    int received = -1;
    struct cmsghdr *rights = CMSG_FIRSTHDR(&reply);
    if (rights && rights->cmsg_type == SCM_RIGHTS) memcpy(&received, CMSG_DATA(rights), sizeof(int));
    printf("recvmsg=%zd byte=%c fd=%s cloexec=%d\n", got, byte, received >= 0 ? "ok" : "none",
           (fcntl(received, F_GETFD) & FD_CLOEXEC) != 0);
    char *keymap = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, received, 0);
    printf("host-memfd=%s\n", keymap != MAP_FAILED ? keymap : "unmapped");
    strcpy(keymap + 64, "guest wrote");

    /* A read-only descriptor (a compositor's keymap) maps read-only or privately only. */
    got = recvmsg(sock, &reply, MSG_CMSG_CLOEXEC);
    int readonly = -1;
    rights = CMSG_FIRSTHDR(&reply);
    if (rights && rights->cmsg_type == SCM_RIGHTS) memcpy(&readonly, CMSG_DATA(rights), sizeof(int));
    char *shared_ro = mmap(NULL, 4096, PROT_READ, MAP_SHARED, readonly, 0);
    printf("readonly-shared-read=%s\n", shared_ro != MAP_FAILED ? shared_ro : "unmapped");
    errno = 0;
    void *widened = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, readonly, 0);
    printf("readonly-shared-write=%s\n", widened == MAP_FAILED && errno == EACCES ? "EACCES" : "mapped");
    char *private_copy = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE, readonly, 0);
    printf("readonly-private-write=%s\n", private_copy != MAP_FAILED ? "ok" : "failed");
    errno = 0;
    ssize_t wrote = write(readonly, "x", 1);
    printf("readonly-write=%zd %s\n", wrote, errno == EBADF ? "EBADF" : "other");
    /* A host pipe's read end: the read waits for the host program's late write. */
    got = recvmsg(sock, &reply, MSG_CMSG_CLOEXEC);
    int incoming = -1;
    rights = CMSG_FIRSTHDR(&reply);
    if (rights && rights->cmsg_type == SCM_RIGHTS) memcpy(&incoming, CMSG_DATA(rights), sizeof(int));
    char late[8] = {0};
    printf("host-pipe-read=%zd %s\n", read(incoming, late, sizeof(late) - 1), late);
    printf("done=%zd\n", write(sock, "d", 1));
    printf("ack=%zd\n", read(sock, &byte, 1));
    return 0;
}
