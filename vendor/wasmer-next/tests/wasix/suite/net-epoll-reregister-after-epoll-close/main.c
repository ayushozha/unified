// Registering an object in a second epoll instance, after the first one that
// watched it has closed, must complete and deliver the pipe's readiness to the
// new epoll instance.
// See <https://github.com/wasmerio/wasmer/pull/7091>.
//#ExpectedStdout: 0
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/epoll.h>
#include <unistd.h>

int main(void) {
  int p[2];
  assert(pipe(p) == 0);

  int first = epoll_create1(0);
  assert(first >= 0);
  struct epoll_event event = {.events = EPOLLIN, .data.fd = p[0]};
  assert(epoll_ctl(first, EPOLL_CTL_ADD, p[0], &event) == 0);
  assert(close(first) == 0);

  int second = epoll_create1(0);
  assert(second >= 0);
  assert(epoll_ctl(second, EPOLL_CTL_ADD, p[0], &event) == 0);
  assert(write(p[1], "x", 1) == 1);
  struct epoll_event ready = {0};
  assert(epoll_wait(second, &ready, 1, 1000) == 1);
  assert(ready.events & EPOLLIN);
  assert(ready.data.fd == p[0]);

  printf("0");
  return 0;
}
