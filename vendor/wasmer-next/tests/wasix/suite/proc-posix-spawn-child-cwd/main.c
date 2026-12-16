// See <https://github.com/wasmerio/wasmer/pull/6992>.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

static void require(int condition, const char *what) {
  if (!condition) {
    fprintf(stderr, "%s failed\n", what);
    exit(1);
  }
}

static int check_spawn(const char *label, const char *file,
                       const posix_spawn_file_actions_t *actions, int search,
                       int expected_error, int expected_exit) {
  char *argv[] = {(char *)file, NULL};
  pid_t pid = -42;
  int err = search ? posix_spawnp(&pid, file, actions, NULL, argv, environ)
                   : posix_spawn(&pid, file, actions, NULL, argv, environ);
  int failed = 0;
  if (err != expected_error) {
    fprintf(stderr, "%s: spawn returned %d (%s), expected %d (%s)\n", label,
            err, strerror(err), expected_error, strerror(expected_error));
    failed = 1;
  }
  if (err == 0) {
    int status = 0;
    pid_t waited = pid > 0 ? waitpid(pid, &status, 0) : -1;
    if (pid <= 0 || waited != pid || !WIFEXITED(status) ||
        WEXITSTATUS(status) != expected_exit) {
      fprintf(stderr, "%s: pid=%d waitpid=%d status=%d, expected exit %d\n",
              label, (int)pid, (int)waited, status, expected_exit);
      failed = 1;
    }
  } else if (pid != -42) {
    fprintf(stderr, "%s: failed spawn published pid %d\n", label, (int)pid);
    failed = 1;
  }

  if (expected_error != 0) {
    errno = 0;
    pid_t waited = waitpid(-1, NULL, WNOHANG);
    if (waited != -1 || errno != ECHILD) {
      fprintf(stderr, "%s: waitpid(-1) returned %d, errno=%d, expected ECHILD\n",
              label, (int)waited, errno);
      failed = 1;
    }
  }

  char cwd[32];
  if (!getcwd(cwd, sizeof cwd) || strcmp(cwd, "/t") != 0) {
    fprintf(stderr, "%s: parent cwd changed\n", label);
    failed = 1;
  }
  return failed;
}

int main(void) {
  int failed = 0;
  posix_spawn_file_actions_t actions;
  require(!posix_spawn_file_actions_init(&actions), "actions init");
  require(!posix_spawn_file_actions_addchdir_np(&actions, "chdir"), "addchdir");
  failed |= check_spawn("bare relative executable", "tool", &actions, 0, 0, 11);
  failed |= check_spawn("dot-relative executable", "./tool", &actions, 0, 0, 11);
  failed |= check_spawn("relative subdirectory", "bin/tool", &actions, 0, 0, 12);
  failed |= check_spawn("spawnp with slash", "./tool", &actions, 1, 0, 11);
  failed |= check_spawn("absolute executable", "/t/tool", &actions, 1, 0, 10);

  const char *paths[] = {"missing:bin:/missing", ":/missing", "/missing:",
                         "/missing::/also-missing", ""};
  for (size_t i = 0; i < sizeof paths / sizeof paths[0]; i++) {
    char label[64];
    snprintf(label, sizeof label, "spawnp PATH=\"%s\"", paths[i]);
    require(!setenv("PATH", paths[i], 1), "setenv");
    failed |= check_spawn(label, "tool", &actions, 1, 0, i == 0 ? 12 : 11);
  }
  failed |= check_spawn("missing on PATH", "missing", &actions, 1, ENOENT, 0);
  require(!posix_spawn_file_actions_destroy(&actions), "actions destroy");

  int dir = open("chdir", O_RDONLY | O_DIRECTORY);
  require(dir >= 0, "open directory");
  require(!posix_spawn_file_actions_init(&actions), "actions init");
  require(!posix_spawn_file_actions_addfchdir_np(&actions, dir), "addfchdir");
  failed |= check_spawn("fchdir", "tool", &actions, 0, 0, 11);
  require(!posix_spawn_file_actions_addchdir_np(&actions, "bin"),
          "addchdir after fchdir");
  failed |= check_spawn("fchdir then relative chdir", "./tool", &actions, 0, 0,
                        12);
  require(!posix_spawn_file_actions_destroy(&actions), "actions destroy");
  require(!close(dir), "close directory");

  require(!posix_spawn_file_actions_init(&actions), "actions init");
  require(!posix_spawn_file_actions_addchdir_np(&actions, "missing"), "addchdir");
  failed |= check_spawn("missing chdir target", "/t/tool", &actions, 0, ENOENT,
                        0);
  require(!posix_spawn_file_actions_destroy(&actions), "actions destroy");

  require(!posix_spawn_file_actions_init(&actions), "actions init");
  // A repeated run may reuse the runner's build directory.
  unlink("before-chdir");
  unlink("chdir/after-chdir");
  require(!posix_spawn_file_actions_addopen(&actions, 20, "before-chdir",
                                           O_WRONLY | O_CREAT | O_EXCL, 0600),
          "addopen before chdir");
  require(!posix_spawn_file_actions_addchdir_np(&actions, "chdir"), "addchdir");
  require(!posix_spawn_file_actions_addopen(&actions, 21, "after-chdir",
                                           O_WRONLY | O_CREAT | O_EXCL, 0600),
          "addopen after chdir");
  failed |= check_spawn("ordered addopen", "/t/tool", &actions, 0, 0, 10);
  if (access("before-chdir", F_OK) != 0 ||
      access("chdir/after-chdir", F_OK) != 0 ||
      access("chdir/before-chdir", F_OK) == 0 || access("after-chdir", F_OK) == 0) {
    fprintf(stderr, "ordered addopen: files created in the wrong directories\n");
    failed = 1;
  }
  require(!posix_spawn_file_actions_destroy(&actions), "actions destroy");

  failed |= check_spawn("missing executable", "/t/missing", NULL, 0, ENOENT, 0);
  failed |= check_spawn("invalid executable", "/t/invalid", NULL, 0, ENOEXEC, 0);
  if (failed)
    return 1;
  puts("spawn child cwd checks passed");
  return 0;
}
