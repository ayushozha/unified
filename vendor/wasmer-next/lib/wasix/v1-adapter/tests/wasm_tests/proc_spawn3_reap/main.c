// A reaped proc_spawn3 child leaves the process table: proc_parent no longer
// finds it after waitpid.
// See <https://github.com/wasmerio/wasmer/issues/6787>.
//#ExpectedStdout: reaped 64 WASIX v1 children
#include <assert.h>
#include <stdio.h>
#include <sys/wait.h>
#include <unistd.h>
#include <wasi/api_wasix.h>

int main(int argc, char **argv) {
  if (argc > 1) {
    return 7;
  }

  const uint8_t *child_args[] = {(const uint8_t *)"main",
                                 (const uint8_t *)"child"};
  for (int i = 0; i < 64; i++) {
    __wasi_pid_t pid = 0;
    assert(__wasi_proc_spawn3("./main", child_args, 2, NULL, 0, NULL, 0, NULL,
                              0, __WASI_BOOL_FALSE, "", &pid) ==
           __WASI_ERRNO_SUCCESS);
    assert(pid > 0);

    __wasi_pid_t parent;
    assert(__wasi_proc_parent(pid, &parent) == __WASI_ERRNO_SUCCESS);
    assert(parent == (__wasi_pid_t)getpid());

    int status;
    assert(waitpid(pid, &status, 0) == pid);
    assert(WIFEXITED(status) && WEXITSTATUS(status) == 7);
    assert(__wasi_proc_parent(pid, &parent) == __WASI_ERRNO_BADF);
  }
  puts("reaped 64 WASIX v1 children");
  return 0;
}
