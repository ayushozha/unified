// A forked child holds copies of the parent's descriptors. Its closing them, or
// exiting, closes only those copies: the parent's registrations and their data
// must survive, as they do on Linux, or a parent event loop that forks a helper
// stops seeing events.
// See <https://github.com/wasmerio/wasmer/pull/7091>.
//#BuildEnv: WASIXCC_WASM_EXCEPTIONS=no
//#Config: exit
//#Args: exit
//#ExpectedStdout: 0
//#Config: close
//#Args: close
//#ExpectedStdout: 0
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/wait.h>
#include <unistd.h>

static void signal_event(int fd) {
  uint64_t one = 1;
  assert(write(fd, &one, sizeof(one)) == sizeof(one));
}

static void run_child(int ep, int efd, int close_first) {
  pid_t pid = fork();
  assert(pid >= 0);
  if (pid == 0) {
    if (close_first) {
      assert(close(efd) == 0);
      assert(close(ep) == 0);
    }
    _exit(0);
  }
  int status = 0;
  assert(waitpid(pid, &status, 0) == pid);
  assert(WIFEXITED(status) && WEXITSTATUS(status) == 0);
}

int main(int argc, char** argv) {
  assert(argc == 2);
  int close_first = strcmp(argv[1], "close") == 0;
  assert(close_first || strcmp(argv[1], "exit") == 0);
  int ep = epoll_create1(0);
  int efd = eventfd(0, 0);
  assert(ep >= 0 && efd >= 0);
  // Not a descriptor number, and 32 bits: WASIX v1's libc reports only 32 bits
  // of epoll_data.
  const uint32_t cookie = UINT32_C(0x9abcdef0);
  struct epoll_event event = {.events = EPOLLIN, .data.u32 = cookie};
  assert(epoll_ctl(ep, EPOLL_CTL_ADD, efd, &event) == 0);
  run_child(ep, efd, close_first);
  signal_event(efd);
  struct epoll_event ready = {0};
  assert(epoll_wait(ep, &ready, 1, 1000) == 1);
  assert(ready.events & EPOLLIN);
  assert(ready.data.u32 == cookie);

  printf("0");
  return 0;
}
