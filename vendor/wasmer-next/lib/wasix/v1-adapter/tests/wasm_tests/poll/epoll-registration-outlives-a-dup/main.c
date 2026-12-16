// A registration belongs to the open file description, not to one descriptor
// number (epoll(7)): closing one of two descriptors for the same object keeps
// it and its data, and so does closing an epoll descriptor while a dup of it
// remains.
// See <https://github.com/wasmerio/wasmer/pull/7091>.
//#Config: watched
//#Args: watched
//#ExpectedStdout: 0
//#Config: epoll
//#Args: epoll
//#ExpectedStdout: 0
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <unistd.h>

// The cookie is not a descriptor number, so an event that lost its registered
// data cannot pass for one that kept it. It is 32 bits wide: WASIX v1's libc
// reports only 32 bits of epoll_data.
static void check_registration(int ep, int efd, int duplicate_epoll) {
  const uint32_t cookie = UINT32_C(0x9abcdef0);
  struct epoll_event event = {.events = EPOLLIN, .data.u32 = cookie};
  assert(epoll_ctl(ep, EPOLL_CTL_ADD, efd, &event) == 0);

  int original = duplicate_epoll ? ep : efd;
  int duplicate = dup(original);
  assert(duplicate >= 0);
  assert(close(original) == 0);
  if (duplicate_epoll) {
    ep = duplicate;
  } else {
    efd = duplicate;
  }

  uint64_t one = 1;
  assert(write(efd, &one, sizeof(one)) == sizeof(one));
  struct epoll_event ready = {0};
  assert(epoll_wait(ep, &ready, 1, 1000) == 1);
  assert(ready.events & EPOLLIN);
  assert(ready.data.u32 == cookie);
  assert(close(efd) == 0);
  assert(close(ep) == 0);
}

int main(int argc, char** argv) {
  assert(argc == 2);
  int ep = epoll_create1(0);
  int efd = eventfd(0, 0);
  assert(ep >= 0 && efd >= 0);

  int duplicate_epoll = strcmp(argv[1], "epoll") == 0;
  assert(duplicate_epoll || strcmp(argv[1], "watched") == 0);
  check_registration(ep, efd, duplicate_epoll);
  printf("0");
  return 0;
}
