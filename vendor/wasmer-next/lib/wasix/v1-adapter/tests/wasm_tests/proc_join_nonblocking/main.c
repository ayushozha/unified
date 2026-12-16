// See <https://github.com/wasmerio/wasmer/pull/7046>.
//#BuildEnv: WASIXCC_WASM_EXCEPTIONS=no
//#ExpectedStdout: proc_join preserved the pending children
#include <assert.h>
#include <stdio.h>
#include <unistd.h>
#include <wasi/api_wasix.h>

enum { PID_NONE = 0, PID_SOME = 1 };

static void expect_pending(__wasi_option_pid_t pid) {
  __wasi_join_status_t status = {.tag = __WASI_JOIN_STATUS_TYPE_EXIT_NORMAL};
  assert(__wasi_proc_join(&pid, __WASI_JOIN_FLAGS_NON_BLOCKING, &status) ==
         __WASI_ERRNO_SUCCESS);
  assert(pid.tag == PID_SOME && pid.u.some == 0);
  assert(status.tag == __WASI_JOIN_STATUS_TYPE_NOTHING);
}

static void poll_then_reap(int any_child) {
  int release[2];
  assert(pipe(release) == 0);
  pid_t child = fork();
  assert(child >= 0);
  char byte = 'x';
  if (child == 0) {
    close(release[1]);
    _exit(read(release[0], &byte, 1) == 1 ? 37 : 1);
  }

  close(release[0]);
  __wasi_option_pid_t specific = {.tag = PID_SOME, .u.some = child};
  __wasi_option_pid_t any = {.tag = PID_NONE};
  expect_pending(specific);
  expect_pending(any);
  assert(write(release[1], &byte, 1) == 1);
  close(release[1]);

  __wasi_option_pid_t pid = any_child ? any : specific;
  __wasi_join_status_t status;
  assert(__wasi_proc_join(&pid, 0, &status) == __WASI_ERRNO_SUCCESS);
  assert(pid.tag == PID_SOME && pid.u.some == child);
  assert(status.tag == __WASI_JOIN_STATUS_TYPE_EXIT_NORMAL);
  assert(status.u.exit_normal == 37);

  assert(__wasi_proc_join(&specific, 0, &status) == __WASI_ERRNO_CHILD);
  assert(__wasi_proc_join(&any, __WASI_JOIN_FLAGS_NON_BLOCKING, &status) ==
         __WASI_ERRNO_CHILD);
}

int main(void) {
  poll_then_reap(0);
  poll_then_reap(1);
  puts("proc_join preserved the pending children");
  return 0;
}
