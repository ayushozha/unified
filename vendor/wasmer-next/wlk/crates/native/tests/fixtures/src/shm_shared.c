#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

/* POSIX shared memory as glibc and Chromium use it, and a writable shared mapping of a plain
 * file: created, opened twice, unlinked, then mapped and shared with a child. */
int main(int argc, char **argv) {
    char name[64];
    snprintf(name, sizeof name, "/wlk-shm-%d", getpid());
    int fd = shm_open(name, O_RDWR | O_CREAT | O_EXCL, 0600);
    char path[80];
    snprintf(path, sizeof path, "/dev/shm%s", name);
    int ro = open(path, O_RDONLY);
    printf("open=%d %d\n", fd >= 0, ro >= 0);
    struct stat rw_st, ro_st;
    fstat(fd, &rw_st);
    fstat(ro, &ro_st);
    printf("same-inode=%d\n", rw_st.st_dev == ro_st.st_dev && rw_st.st_ino == ro_st.st_ino);
    printf("fallocate=%d\n", posix_fallocate(fd, 0, 8192));
    printf("unlink=%d\n", shm_unlink(name));
    fstat(fd, &rw_st);
    printf("size=%lld\n", (long long)rw_st.st_size);
    char *rw = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    char *view = mmap(NULL, 8192, PROT_READ, MAP_SHARED, ro, 0);
    printf("mapped=%d %d\n", rw != MAP_FAILED, view != MAP_FAILED);
    errno = 0;
    void *denied = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_SHARED, ro, 0);
    printf("ro-write-map=%s\n", denied == MAP_FAILED && errno == EACCES ? "EACCES" : "other");
    pid_t child = fork();
    if (child == 0) {
        strcpy(rw, "from-child");
        _exit(0);
    }
    waitpid(child, NULL, 0);
    printf("fork-shared=%s\n", view);
    char buf[16] = {0};
    printf("pread=%zd %s\n", pread(ro, buf, 10, 0), buf);
    close(fd);
    close(ro);

    /* A file of the root: a writable shared mapping writes the file. */
    const char *dir = argc > 1 ? argv[1] : "/tmp";
    char file[256];
    snprintf(file, sizeof file, "%s/wlk-shared-%d", dir, getpid());
    int plain = open(file, O_RDWR | O_CREAT | O_EXCL, 0600);
    printf("file-ftruncate=%d\n", ftruncate(plain, 4096));
    char *mapped = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, plain, 0);
    char *reader = mmap(NULL, 4096, PROT_READ, MAP_SHARED, plain, 0);
    printf("file-mapped=%d %d\n", mapped != MAP_FAILED, reader != MAP_FAILED);
    strcpy(mapped, "through-mapping");
    memset(buf, 0, sizeof buf);
    printf("file-pread=%zd %s\n", pread(plain, buf, 15, 0), buf);
    printf("file-pwrite=%zd\n", pwrite(plain, "WRITE", 5, 0));
    printf("file-mapping-sees-write=%.15s\n", mapped);
    /* SQLite reads its database through a read-only shared mapping while it pwrites. */
    printf("file-readonly-mapping-sees-write=%.15s\n", reader);
    printf("file-msync=%d\n", msync(mapped, 4096, MS_SYNC));
    close(plain);
    unlink(file);
    return 0;
}
