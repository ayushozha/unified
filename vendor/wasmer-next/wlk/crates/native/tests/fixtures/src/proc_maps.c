#define _GNU_SOURCE
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
#include <sys/stat.h>
#include <unistd.h>

static int contains(const char *path, const char *needle) {
    FILE *file = fopen(path, "re");
    if (!file) return -1;
    char line[512];
    int found = 0;
    while (fgets(line, sizeof(line), file)) found |= strstr(line, needle) != NULL;
    fclose(file);
    return found;
}

static void *hold(void *gate) {
    pthread_mutex_lock(gate);
    pthread_mutex_unlock(gate);
    return NULL;
}

int main(void) {
    /* glibc finds the main thread's stack in /proc/self/maps. */
    pthread_attr_t attr;
    int rc = pthread_getattr_np(pthread_self(), &attr);
    void *base = NULL;
    size_t size = 0;
    pthread_attr_getstack(&attr, &base, &size);
    int local;
    char *here = (char *)&local;
    printf("getattr-np=%d stack-contains-local=%d\n", rc,
           here >= (char *)base && here < (char *)base + size);

    printf("maps-stack=%d\n", contains("/proc/self/maps", "[stack]"));
    printf("thread-self-maps=%d\n", contains("/proc/thread-self/maps", "[stack]"));
    char path[64];
    snprintf(path, sizeof(path), "/proc/%d/smaps", getpid());
    printf("pid-smaps=%d\n", contains(path, "Rss:"));
    int fd = open("/proc/self/auxv", O_RDONLY | O_CLOEXEC);
    unsigned long entry[2] = {1, 1};
    ssize_t got = read(fd, entry, sizeof(entry));
    printf("auxv=%d cloexec=%d\n", got == sizeof(entry) && entry[0] != 0,
           (fcntl(fd, F_GETFD) & FD_CLOEXEC) != 0);
    close(fd);

    /* /proc/self/mem reads the live native memory, after a change made since the open. */
    static char probe[] = "before";
    fd = open("/proc/self/mem", O_RDONLY | O_CLOEXEC);
    strcpy(probe, "after!");
    char seen[8] = {0};
    ssize_t read_mem = pread(fd, seen, 6, (off_t)(unsigned long)probe);
    printf("mem=%zd %s\n", read_mem, seen);
    close(fd);

    /* Linux counts two links plus one per thread; Chromium's sandbox helpers rely on it. */
    struct stat task;
    stat("/proc/self/task/", &task);
    printf("task-links=%lu\n", (unsigned long)task.st_nlink);
    pthread_t thread;
    pthread_mutex_t gate = PTHREAD_MUTEX_INITIALIZER;
    pthread_mutex_lock(&gate);
    pthread_create(&thread, NULL, hold, &gate);
    stat("/proc/self/task", &task);
    printf("task-links-two-threads=%lu\n", (unsigned long)task.st_nlink);
    struct statx sx;
    statx(AT_FDCWD, "/proc/self/task", 0, STATX_NLINK, &sx);
    printf("task-links-statx=%u\n", sx.stx_nlink);
    int dir = open("/proc/self/task", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    fstat(dir, &task);
    printf("task-links-fstat=%lu\n", (unsigned long)task.st_nlink);
    close(dir);
    /* Only procfs task directories: another directory named task keeps its own count. */
    char other[] = "/tmp/wlk-task-XXXXXX";
    char named[64];
    if (mkdtemp(other) == NULL) return 66;
    snprintf(named, sizeof named, "%s/task", other);
    mkdir(named, 0700);
    stat(named, &task);
    printf("other-task-links=%lu\n", (unsigned long)task.st_nlink);
    rmdir(named);
    rmdir(other);
    pthread_mutex_unlock(&gate);
    pthread_join(thread, NULL);
    return 0;
}
