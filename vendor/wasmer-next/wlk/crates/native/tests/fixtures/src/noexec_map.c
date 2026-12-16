#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <sched.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <unistd.h>

/* A bind remount of a directory with MS_NOEXEC refuses executable mappings of its files,
 * shared or private, as Linux does, while plain shared mappings still work. */
int main(int argc, char **argv) {
    if (argc != 2) return 64;
    const char *dir = argv[1];
    if (unshare(CLONE_NEWUSER | CLONE_NEWNS) != 0) return 65;
    printf("bind=%d\n", mount(dir, dir, NULL, MS_BIND, NULL));
    printf("remount-noexec=%d\n", mount(NULL, dir, NULL, MS_REMOUNT | MS_BIND | MS_NOEXEC, NULL));
    char path[256];
    snprintf(path, sizeof path, "%s/file", dir);
    int fd = open(path, O_RDWR | O_CREAT, 0600);
    if (fd < 0 || ftruncate(fd, 4096) != 0) return 66;
    errno = 0;
    void *exec = mmap(NULL, 4096, PROT_READ | PROT_EXEC, MAP_SHARED, fd, 0);
    printf("exec-shared-map=%s\n", exec == MAP_FAILED ? strerrorname_np(errno) : "ok");
    errno = 0;
    void *private_exec = mmap(NULL, 4096, PROT_READ | PROT_EXEC, MAP_PRIVATE, fd, 0);
    printf("exec-private-map=%s\n", private_exec == MAP_FAILED ? strerrorname_np(errno) : "ok");
    void *read = mmap(NULL, 4096, PROT_READ, MAP_SHARED, fd, 0);
    printf("read-shared-map=%s\n", read == MAP_FAILED ? strerrorname_np(errno) : "ok");
    printf("umount=%d\n", umount2(dir, MNT_DETACH));
    return 0;
}
