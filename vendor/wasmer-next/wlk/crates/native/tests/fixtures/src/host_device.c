#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <sys/wait.h>
#include <unistd.h>

/* A host character device the supervisor passes through (a stand-in for a DRM render node):
 * reads, fstat, ioctls and mappings act on the host device, also on a dup and in a forked
 * child, and it can be closed and opened again. */
int main(int argc, char **argv) {
    const char *path = argc > 1 ? argv[1] : "/dev/zero";
    int fd = open(path, O_RDWR | O_CLOEXEC);
    printf("open=%d\n", fd >= 0);
    struct stat st;
    fstat(fd, &st);
    printf("chr=%d rdev=%u:%u\n", S_ISCHR(st.st_mode), major(st.st_rdev), minor(st.st_rdev));
    char buf[4] = {1, 1, 1, 1};
    ssize_t got = read(fd, buf, 4);
    printf("read=%zd zero=%d\n", got, buf[0] == 0 && buf[3] == 0);
    int value = 0;
    errno = 0;
    int rc = ioctl(fd, FIONREAD, &value);
    printf("ioctl=%d %s\n", rc, rc == 0 ? "ok" : strerrorname_np(errno));
    char *private_map = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, 0);
    printf("private-map=%d zero=%d\n", private_map != MAP_FAILED,
           private_map != MAP_FAILED && private_map[100] == 0);
    char *shared = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    printf("shared-map=%d\n", shared != MAP_FAILED);
    fflush(stdout);
    pid_t child = fork();
    if (child == 0) {
        /* The child maps the inherited descriptor itself, and writes to the shared mapping. */
        char *own = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE, fd, 0);
        strcpy(shared, own != MAP_FAILED ? "child" : "fail");
        _exit(0);
    }
    waitpid(child, NULL, 0);
    printf("fork-shared=%s\n", shared);
    int copy = dup(fd);
    char *again = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, copy, 0);
    printf("dup-map=%d\n", again != MAP_FAILED);
    printf("close=%d %d\n", close(copy), close(fd));
    fd = open(path, O_RDONLY | O_CLOEXEC);
    again = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, fd, 0);
    printf("reopen-map=%d\n", again != MAP_FAILED);
    return 0;
}
