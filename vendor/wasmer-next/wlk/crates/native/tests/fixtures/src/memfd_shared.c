#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

static int thread_memfd;

/* A thread, not the leader, maps the memfd writable and ends the process. */
static void *map_and_exit(void *code) {
    char *map = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, thread_memfd, 0);
    if (map != MAP_FAILED) map[0] = 't';
    usleep(50000);
    _exit((int)(long)code);
}

int main(void) {
    int fd = memfd_create("wlk-test", MFD_CLOEXEC | MFD_ALLOW_SEALING);
    printf("memfd=%s cloexec=%d\n", fd >= 0 ? "ok" : "failed", (fcntl(fd, F_GETFD) & FD_CLOEXEC) != 0);
    printf("ftruncate=%d\n", ftruncate(fd, 8192));
    struct stat st;
    fstat(fd, &st);
    printf("size=%lld regular=%d\n", (long long)st.st_size, S_ISREG(st.st_mode));

    char *one = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    char *two = mmap(NULL, 8192, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    printf("mapped=%d\n", one != MAP_FAILED && two != MAP_FAILED && one != two);
    strcpy(one + 4096, "aliased");
    printf("alias=%s\n", two + 4096);

    pid_t child = fork();
    if (child == 0) {
        strcpy(two, "from-child");
        _exit(0);
    }
    waitpid(child, NULL, 0);
    printf("fork-shared=%s\n", one);

    printf("pwrite=%zd\n", pwrite(fd, "written", 7, 100));
    printf("mapping-sees-write=%.7s\n", one + 100);
    char buf[8] = {0};
    printf("pread=%zd %s\n", pread(fd, buf, 7, 4096), buf);

    errno = 0;
    int busy = fcntl(fd, F_ADD_SEALS, F_SEAL_WRITE);
    printf("seal-while-mapped=%d %s\n", busy, errno == EBUSY ? "EBUSY" : "other");
    printf("munmap=%d %d\n", munmap(one, 8192), munmap(two, 8192));
    printf("seal=%d\n", fcntl(fd, F_ADD_SEALS, F_SEAL_WRITE | F_SEAL_SHRINK | F_SEAL_GROW));
    printf("seals=%d\n", fcntl(fd, F_GET_SEALS) == (F_SEAL_WRITE | F_SEAL_SHRINK | F_SEAL_GROW));
    errno = 0;
    ssize_t denied = write(fd, "x", 1);
    printf("sealed-write=%zd %s\n", denied, errno == EPERM ? "EPERM" : "other");
    char *ro = mmap(NULL, 8192, PROT_READ, MAP_SHARED, fd, 0);
    printf("sealed-read-map=%s\n", ro != MAP_FAILED ? ro : "failed");
    int dup_fd = dup(fd);
    printf("dup-sees-seals=%d\n", fcntl(dup_fd, F_GET_SEALS) == (F_SEAL_WRITE | F_SEAL_SHRINK | F_SEAL_GROW));
    close(dup_fd);
    close(fd);
    printf("after-close=%s\n", ro);

    /* Once a child is waited for, its mappings are gone, whichever thread ended it. */
    thread_memfd = memfd_create("wlk-thread-exit", MFD_CLOEXEC | MFD_ALLOW_SEALING);
    if (ftruncate(thread_memfd, 4096) != 0) return 70;
    fflush(stdout);
    pid_t exiting = fork();
    if (exiting == 0) {
        pthread_t thread;
        pthread_create(&thread, NULL, map_and_exit, (void *)0L);
        for (;;) pause();
    }
    int status = 0;
    waitpid(exiting, &status, 0);
    printf("thread-exit-status=%d seal-after-wait=%d\n", WEXITSTATUS(status),
           fcntl(thread_memfd, F_ADD_SEALS, F_SEAL_WRITE));

    /* The leader leaves first (pthread_exit); the other thread's _exit sets the status. */
    thread_memfd = memfd_create("wlk-leader-left", MFD_CLOEXEC | MFD_ALLOW_SEALING);
    if (ftruncate(thread_memfd, 4096) != 0) return 71;
    fflush(stdout);
    exiting = fork();
    if (exiting == 0) {
        pthread_t thread;
        pthread_create(&thread, NULL, map_and_exit, (void *)3L);
        pthread_exit(NULL);
    }
    status = 0;
    waitpid(exiting, &status, 0);
    printf("leader-left-status=%d seal-after-wait=%d\n", WEXITSTATUS(status),
           fcntl(thread_memfd, F_ADD_SEALS, F_SEAL_WRITE));
    return 0;
}
