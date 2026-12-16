#define _GNU_SOURCE
#include <fcntl.h>
#include <stdio.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

/* The native copies of a passed-through device's descriptor (its twins) go with the WLK
 * descriptors they belong to; the test inspects the tracee's native descriptors at "ready". */
int main(int argc, char **argv) {
    const char *path = argc > 1 ? argv[1] : "/dev/zero";
    int value;
    /* dup2 over a descriptor with a twin closes the twin. */
    int replaced = open(path, O_RDONLY | O_CLOEXEC);
    ioctl(replaced, FIONREAD, &value);
    int pipe_fds[2];
    if (pipe(pipe_fds) != 0) return 64;
    printf("dup2=%d\n", dup2(pipe_fds[0], replaced) == replaced);
    /* close_range over a descriptor with a twin closes the twin. */
    int ranged = open(path, O_RDONLY | O_CLOEXEC);
    void *map = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, ranged, 0);
    printf("close-range=%d %d\n", map != MAP_FAILED, close_range(ranged, ranged, 0));
    /* A descriptor kept: its twin is close-on-exec, and a forked child uses its copy. */
    int kept = open(path, O_RDONLY);
    ioctl(kept, FIONREAD, &value);
    fflush(stdout);
    pid_t child = fork();
    if (child == 0) {
        ioctl(kept, FIONREAD, &value);
        _exit(0);
    }
    waitpid(child, NULL, 0);
    printf("kept=%d\nready\n", kept);
    fflush(stdout);
    for (;;) pause();
}
