// A spawn OPEN action places the file at exactly the requested child fd.
// See <https://github.com/wasmerio/wasmer/pull/6991>.
//#Config: occupied
//#Args: occupied
//#Config: empty
//#Args: empty
//#Config: ordered
//#Args: ordered
//#Config: stdio
//#Args: stdio
//#ExpectedStdout: parent stdout
//#Config: stdout-alias
//#Args: stdout-alias
//#ExpectedStdout: ST
//#Config: alias-cloexec
//#Args: alias-cloexec
//#Config: alias-rights
//#Args: alias-rights
//#Config: stdin-alias
//#Args: stdin-alias
//#Stdin: AB
//#Config: missing
//#Args: missing
//#Config: preopen
//#Args: preopen
//#Config: huge
//#Args: huge
//#Config: at-fd-limit
//#Args: at-fd-limit

#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
#include <wasi/api_wasix.h>

#define OCCUPIED_FD 10
#define EMPTY_FD 11
#define ORDERED_FD 12
#define FAILURE_FD 14

static void write_file(const char* path, char value) {
  int fd = open(path, O_CREAT | O_TRUNC | O_RDWR, 0644);
  assert(fd >= 0);
  assert(write(fd, &value, 1) == 1);
  assert(close(fd) == 0);
}

static char read_at(int fd) {
  char value = 0;
  assert(pread(fd, &value, 1, 0) == 1);
  return value;
}

static __wasi_proc_spawn_fd_op_t open_op(__wasi_fd_t fd, const char* path,
                                         __wasi_oflags_t oflags,
                                         __wasi_rights_t rights,
                                         __wasi_fdflags_t fdflags,
                                         __wasi_fdflagsext_t fdflagsext) {
  __wasi_proc_spawn_fd_op_t op = {0};
  op.cmd = __WASI_PROC_SPAWN_FD_OP_NAME_OPEN;
  op.fd = fd;
  op.path = (uint8_t*)path;
  op.path_len = strlen(path);
  op.dirflags = __WASI_LOOKUPFLAGS_SYMLINK_FOLLOW;
  op.oflags = oflags;
  op.fs_rights_base = rights;
  op.fs_rights_inheriting = rights;
  op.fdflags = fdflags;
  op.fdflagsext = fdflagsext;
  return op;
}

static __wasi_errno_t spawn(const char* child_args,
                            const __wasi_proc_spawn_fd_op_t* ops,
                            size_t ops_len, __wasi_pid_t* pid) {
  char args[128];
  int len = snprintf(args, sizeof(args), "main\n%s", child_args);
  assert(len > 0 && (size_t)len < sizeof(args));
  return __wasi_proc_spawn2("./main", args, "", ops, ops_len, 0, 0, 0, "", pid);
}

static void wait_ok(__wasi_pid_t pid) {
  int status = 0;
  assert(waitpid((pid_t)pid, &status, 0) == (pid_t)pid);
  assert(WIFEXITED(status));
  assert(WEXITSTATUS(status) == 0);
}

static int child_main(int argc, char** argv) {
  assert(argc >= 3);

  if (strcmp(argv[1], "read") == 0) {
    int fd = atoi(argv[2]);
    assert(argc == 4);
    assert(read_at(fd) == argv[3][0]);
    return 0;
  }

  if (strcmp(argv[1], "write") == 0) {
    int fd = atoi(argv[2]);
    assert(argc == 4);
    assert(write(fd, argv[3], strlen(argv[3])) == (ssize_t)strlen(argv[3]));
    return 0;
  }

  if (strcmp(argv[1], "special") == 0) {
    int fd = atoi(argv[2]);
    assert(argc == 3);
    assert(write(fd, "S", 1) == 1);
    __wasi_filesize_t offset;
    assert(__wasi_fd_tell(fd, &offset) == __WASI_ERRNO_SPIPE);
    assert(close(fd) == 0);
    errno = 0;
    assert(write(fd, "X", 1) == -1);
    assert(errno == EBADF);
    assert(write(STDOUT_FILENO, "T\n", 2) == 2);
    return 0;
  }

  if (strcmp(argv[1], "closed") == 0) {
    int fd = atoi(argv[2]);
    errno = 0;
    assert(fcntl(fd, F_GETFD) == -1 && errno == EBADF);
    assert(fcntl(STDOUT_FILENO, F_GETFD) >= 0);
    return 0;
  }

  if (strcmp(argv[1], "readonly") == 0) {
    int fd = atoi(argv[2]);
    errno = 0;
    assert(write(fd, "X", 1) == -1 && errno == EACCES);
    assert(close(fd) == 0);
    return 0;
  }

  if (strcmp(argv[1], "special-read") == 0) {
    int fd = atoi(argv[2]);
    char value = 0;
    assert(read(fd, &value, 1) == 1 && value == 'A');
    __wasi_filesize_t offset;
    assert(__wasi_fd_tell(fd, &offset) == __WASI_ERRNO_SPIPE);
    assert(close(fd) == 0);
    assert(read(STDIN_FILENO, &value, 1) == 1 && value == 'B');
    return 0;
  }

  return strcmp(argv[1], "noop") == 0 ? 0 : 2;
}

static void test_occupied_target(int fill_table) {
  write_file("open-source-a", 'A');
  write_file("open-decoy", 'D');

  int decoy = open("open-decoy", O_RDONLY);
  assert(decoy >= 0);
  assert(dup2(decoy, OCCUPIED_FD) == OCCUPIED_FD);
  if (decoy != OCCUPIED_FD) {
    assert(close(decoy) == 0);
  }

  if (fill_table) {
    // Close-on-exec fillers leave the exec'ed child room to start.
    while (fcntl(OCCUPIED_FD, F_DUPFD_CLOEXEC, 0) >= 0) {
    }
    assert(errno == EMFILE);
  }

  __wasi_proc_spawn_fd_op_t op =
      open_op(OCCUPIED_FD, "open-source-a", 0, __WASI_RIGHTS_FD_READ, 0, 0);
  __wasi_pid_t pid = 0;
  assert(spawn("read\n10\nA", &op, 1, &pid) == __WASI_ERRNO_SUCCESS);
  wait_ok(pid);

  assert(read_at(OCCUPIED_FD) == 'D');
  assert(close(OCCUPIED_FD) == 0);
}

static void test_occupied(void) {
  test_occupied_target(0);
}

static void test_full_table_target(void) {
  test_occupied_target(1);
}

static void test_empty_target(void) {
  assert(fcntl(EMPTY_FD, F_GETFD) == -1 && errno == EBADF);
  write_file("open-source-a", 'A');
  __wasi_proc_spawn_fd_op_t op =
      open_op(EMPTY_FD, "open-source-a", 0, __WASI_RIGHTS_FD_READ, 0, 0);
  __wasi_pid_t pid = 0;
  assert(spawn("read\n11\nA", &op, 1, &pid) == __WASI_ERRNO_SUCCESS);
  wait_ok(pid);
  assert(fcntl(EMPTY_FD, F_GETFD) == -1 && errno == EBADF);
}

static void test_ordered_replacement(void) {
  write_file("open-source-a", 'A');
  write_file("open-source-b", 'B');
  __wasi_proc_spawn_fd_op_t ops[2] = {
      open_op(ORDERED_FD, "open-source-a", 0, __WASI_RIGHTS_FD_READ, 0, 0),
      open_op(ORDERED_FD, "open-source-b", 0, __WASI_RIGHTS_FD_READ, 0, 0),
  };
  __wasi_pid_t pid = 0;
  assert(spawn("read\n12\nB", ops, 2, &pid) == __WASI_ERRNO_SUCCESS);
  wait_ok(pid);
}

static void test_stdio_target(void) {
  unlink("open-stdout");
  __wasi_proc_spawn_fd_op_t op = open_op(
      STDOUT_FILENO, "open-stdout", __WASI_OFLAGS_CREAT | __WASI_OFLAGS_TRUNC,
      __WASI_RIGHTS_FD_WRITE, 0, 0);
  __wasi_pid_t pid = 0;
  assert(spawn("write\n1\nredirected", &op, 1, &pid) == __WASI_ERRNO_SUCCESS);
  wait_ok(pid);

  int fd = open("open-stdout", O_RDONLY);
  assert(fd >= 0);
  char output[16] = {0};
  assert(read(fd, output, sizeof(output)) == 10);
  assert(strcmp(output, "redirected") == 0);
  assert(close(fd) == 0);
  assert(write(STDOUT_FILENO, "parent stdout\n", 14) == 14);
}

static void test_stdout_alias(void) {
  __wasi_proc_spawn_fd_op_t op =
      open_op(OCCUPIED_FD, "/dev/stdout", 0,
              __WASI_RIGHTS_FD_WRITE | __WASI_RIGHTS_FD_TELL, 0, 0);
  __wasi_pid_t pid = 0;
  assert(spawn("special\n10", &op, 1, &pid) == __WASI_ERRNO_SUCCESS);
  wait_ok(pid);
}

static void test_alias_cloexec(void) {
  __wasi_proc_spawn_fd_op_t op =
      open_op(OCCUPIED_FD, "/dev/stdout", 0, __WASI_RIGHTS_FD_WRITE, 0,
              __WASI_FDFLAGSEXT_CLOEXEC);
  __wasi_pid_t pid = 0;
  assert(spawn("closed\n10", &op, 1, &pid) == __WASI_ERRNO_SUCCESS);
  wait_ok(pid);
}

static void test_alias_rights(void) {
  __wasi_proc_spawn_fd_op_t op =
      open_op(OCCUPIED_FD, "/dev/stdout", 0, __WASI_RIGHTS_FD_READ, 0, 0);
  __wasi_pid_t pid = 0;
  assert(spawn("readonly\n10", &op, 1, &pid) == __WASI_ERRNO_SUCCESS);
  wait_ok(pid);
}

static void test_stdin_alias(void) {
  __wasi_proc_spawn_fd_op_t op =
      open_op(OCCUPIED_FD, "/dev/stdin", 0,
              __WASI_RIGHTS_FD_READ | __WASI_RIGHTS_FD_TELL, 0, 0);
  __wasi_pid_t pid = 0;
  assert(spawn("special-read\n10", &op, 1, &pid) == __WASI_ERRNO_SUCCESS);
  wait_ok(pid);
}

static void test_missing_path_closes_only_child_target(void) {
  unlink("open-missing");
  write_file("open-failure-decoy", 'F');
  int decoy = open("open-failure-decoy", O_RDONLY);
  assert(decoy >= 0);
  assert(dup2(decoy, FAILURE_FD) == FAILURE_FD);
  if (decoy != FAILURE_FD) {
    assert(close(decoy) == 0);
  }

  __wasi_proc_spawn_fd_op_t op =
      open_op(FAILURE_FD, "open-missing", 0, __WASI_RIGHTS_FD_READ, 0, 0);
  __wasi_pid_t pid = 0;
  assert(spawn("read\n14\nX", &op, 1, &pid) == __WASI_ERRNO_NOENT);
  assert(read_at(FAILURE_FD) == 'F');
  assert(close(FAILURE_FD) == 0);
}

static void test_protected_target_has_no_side_effect(void) {
  __wasi_prestat_t prestat;
  int target;
  for (target = STDERR_FILENO + 1; target < OCCUPIED_FD; ++target) {
    if (__wasi_fd_prestat_get(target, &prestat) == __WASI_ERRNO_SUCCESS) {
      break;
    }
  }
  assert(target < OCCUPIED_FD);

  write_file("open-protected", 'P');
  __wasi_proc_spawn_fd_op_t op = open_op(
      target, "open-protected", __WASI_OFLAGS_TRUNC, __WASI_RIGHTS_FD_WRITE, 0, 0);
  __wasi_pid_t pid = 0;
  __wasi_errno_t err = spawn("noop\n0", &op, 1, &pid);
  if (err == __WASI_ERRNO_SUCCESS) {
    wait_ok(pid);
  }

  int fd = open("open-protected", O_RDONLY);
  assert(fd >= 0);
  char value;
  ssize_t len = read(fd, &value, 1);
  if (err != __WASI_ERRNO_NOTSUP || len != 1 || value != 'P') {
    fprintf(stderr, "preopen %d: spawn errno=%d, file still intact=%d\n",
            target, err, len == 1 && value == 'P');
  }
  assert(close(fd) == 0);
  assert(__wasi_fd_prestat_get(target, &prestat) == __WASI_ERRNO_SUCCESS);
  assert(err == __WASI_ERRNO_NOTSUP);
  assert(len == 1 && value == 'P');
}

static void test_huge_target_has_no_side_effect(void) {
  unlink("open-huge");
  __wasi_proc_spawn_fd_op_t op = open_op(
      65536, "open-huge", __WASI_OFLAGS_CREAT, __WASI_RIGHTS_FD_WRITE, 0, 0);
  __wasi_pid_t pid = 0;
  __wasi_errno_t err = spawn("write\n65536\nX", &op, 1, &pid);
  if (err == __WASI_ERRNO_SUCCESS) {
    wait_ok(pid);
  }
  int exists = access("open-huge", F_OK);
  if (exists == 0) {
    fprintf(stderr, "invalid target created the file (spawn errno=%d)\n", err);
  }
  assert(err == __WASI_ERRNO_BADF);
  assert(exists == -1 && errno == ENOENT);
}

int main(int argc, char** argv) {
  if (argc > 2) {
    return child_main(argc, argv);
  }
  assert(argc == 2);
  const struct {
    const char* name;
    void (*run)(void);
  } cases[] = {
    {"occupied", test_occupied},
    {"empty", test_empty_target},
    {"ordered", test_ordered_replacement},
    {"stdio", test_stdio_target},
    {"stdout-alias", test_stdout_alias},
    {"alias-cloexec", test_alias_cloexec},
    {"alias-rights", test_alias_rights},
    {"stdin-alias", test_stdin_alias},
    {"missing", test_missing_path_closes_only_child_target},
    {"preopen", test_protected_target_has_no_side_effect},
    {"huge", test_huge_target_has_no_side_effect},
    {"at-fd-limit", test_full_table_target},
  };
  for (size_t i = 0; i < sizeof(cases) / sizeof(cases[0]); ++i) {
    if (strcmp(argv[1], cases[i].name) == 0) {
      cases[i].run();
      return 0;
    }
  }
  return 2;
}
