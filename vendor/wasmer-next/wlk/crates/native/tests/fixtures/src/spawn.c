#define _GNU_SOURCE
#include <errno.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

static int run(const char *path, char *const argv[], int search) {
    pid_t pid;
    int rc = search ? posix_spawnp(&pid, path, NULL, NULL, argv, environ)
                    : posix_spawn(&pid, path, NULL, NULL, argv, environ);
    if (rc != 0) return -rc;
    int status = 0;
    if (waitpid(pid, &status, 0) != pid) return -1000;
    return WIFEXITED(status) ? WEXITSTATUS(status) : 1000 + WTERMSIG(status);
}

int main(int argc, char **argv) {
    if (argc == 3 && strcmp(argv[1], "child") == 0) return atoi(argv[2]);

    char *self[] = {argv[0], "child", "3", NULL};
    printf("posix-spawn=%d\n", run(argv[0], self, 0));
    char *shell[] = {"sh", "-c", "exit 4", NULL};
    printf("posix-spawnp-sh=%d\n", run("sh", shell, 1));
    /* glibc reports the child's exec failure through memory the vfork child shares. */
    char *missing[] = {"/nonexistent/program", NULL};
    printf("posix-spawn-missing=%s\n", run(missing[0], missing, 0) == -ENOENT ? "ENOENT" : "other");
    int status = system("exit 6");
    printf("system=%d\n", WIFEXITED(status) ? WEXITSTATUS(status) : -1);
    fflush(stdout);
    pid_t pid = vfork();
    if (pid == 0) _exit(8);
    waitpid(pid, &status, 0);
    printf("vfork=%d\n", WEXITSTATUS(status));
    return 0;
}
