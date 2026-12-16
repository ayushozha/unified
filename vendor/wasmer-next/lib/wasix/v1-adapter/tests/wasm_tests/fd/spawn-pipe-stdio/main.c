// A child spawned with pipes on its stdio sees a known file type on each that
// is not a terminal or a character device, as it does for a host pipe. libuv
// picks a stdio stream by that type, and EdgeJS discards output on a typeless
// one: its spawnSync got no stdout or stderr from the child.
//#ExpectedStdout: ok
#include <assert.h>
#include <fcntl.h>
#include <spawn.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

static int child(void) {
  for (int fd = STDIN_FILENO; fd <= STDERR_FILENO; fd++) {
    struct stat st;
    if (isatty(fd) || fstat(fd, &st) != 0 || (st.st_mode & S_IFMT) == 0 ||
        S_ISCHR(st.st_mode))
      return 10 + fd;
  }
  char in[8] = {0};
  if (read(STDIN_FILENO, in, sizeof(in) - 1) != 2 || strcmp(in, "in") != 0)
    return 20;
  if (write(STDOUT_FILENO, "out", 3) != 3 || write(STDERR_FILENO, "err", 3) != 3)
    return 21;
  return 0;
}

static void read_all(int fd, const char* expected) {
  char buf[16] = {0};
  size_t len = 0;
  ssize_t n;
  while ((n = read(fd, buf + len, sizeof(buf) - 1 - len)) > 0)
    len += (size_t)n;
  assert(n == 0);
  assert(strcmp(buf, expected) == 0);
  assert(close(fd) == 0);
}

int main(int argc, char** argv) {
  if (argc > 1 && strcmp(argv[1], "child") == 0)
    return child();

  // [0] is the child's end, [1] the parent's, as libuv makes them.
  int pipes[3][2];
  for (int fd = STDIN_FILENO; fd <= STDERR_FILENO; fd++) {
    int ends[2];
    assert(pipe(ends) == 0);
    pipes[fd][0] = fd == STDIN_FILENO ? ends[0] : ends[1];
    pipes[fd][1] = fd == STDIN_FILENO ? ends[1] : ends[0];
    assert(fcntl(ends[0], F_SETFD, FD_CLOEXEC) == 0);
    assert(fcntl(ends[1], F_SETFD, FD_CLOEXEC) == 0);
  }

  posix_spawn_file_actions_t actions;
  assert(posix_spawn_file_actions_init(&actions) == 0);
  for (int fd = STDIN_FILENO; fd <= STDERR_FILENO; fd++)
    assert(posix_spawn_file_actions_adddup2(&actions, pipes[fd][0], fd) == 0);
  char* child_argv[] = {"main", "child", NULL};
  pid_t pid;
  assert(posix_spawn(&pid, "./main", &actions, NULL, child_argv, NULL) == 0);
  assert(posix_spawn_file_actions_destroy(&actions) == 0);
  for (int fd = STDIN_FILENO; fd <= STDERR_FILENO; fd++)
    assert(close(pipes[fd][0]) == 0);

  assert(write(pipes[STDIN_FILENO][1], "in", 2) == 2);
  assert(close(pipes[STDIN_FILENO][1]) == 0);

  // The output fits in the pipes, so the child exits before it is read.
  int status;
  assert(waitpid(pid, &status, 0) == pid);
  if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
    // 10 + fd: that stdio descriptor has no known type or looks like a terminal.
    printf("child failed: status %d\n", status);
    return 1;
  }
  read_all(pipes[STDOUT_FILENO][1], "out");
  read_all(pipes[STDERR_FILENO][1], "err");
  puts("ok");
  return 0;
}
