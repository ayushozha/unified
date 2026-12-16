// Level-triggered epoll reports EPOLLOUT on a fresh socketpair end right after EPOLL_CTL_ADD.
// See <https://github.com/wasmerio/wasmer/pull/6938>.
//#ExpectedStdout: AF_UNIX SOCK_STREAM ok
//#ExpectedStdout: AF_UNIX SOCK_DGRAM ok
//#ExpectedStdout: AF_INET SOCK_STREAM ok
//#ExpectedStdout: pipe ok
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <unistd.h>

static int watch(int fd, uint32_t events) {
  int ep = epoll_create1(0);
  assert(ep >= 0);
  struct epoll_event event = {.events = events, .data.fd = fd};
  assert(epoll_ctl(ep, EPOLL_CTL_ADD, fd, &event) == 0);
  return ep;
}

static void expect_event(int ep, int fd, uint32_t events, int timeout) {
  struct epoll_event out;
  assert(epoll_wait(ep, &out, 1, timeout) == 1);
  assert(out.data.fd == fd);
  assert(out.events == events);
}

static void check_socketpair(int family, int type) {
  int sv[2];
  assert(socketpair(family, type, 0, sv) == 0);
  int writer = watch(sv[0], EPOLLOUT);
  expect_event(writer, sv[0], EPOLLOUT, 0);

  int peer = watch(sv[1], EPOLLIN | EPOLLOUT);
  expect_event(peer, sv[1], EPOLLOUT, 0);

  assert(write(sv[0], "x", 1) == 1);
  expect_event(writer, sv[0], EPOLLOUT, 0);
  expect_event(peer, sv[1], EPOLLIN | EPOLLOUT, 20);

  close(peer);
  close(writer);
  close(sv[1]);
  close(sv[0]);
}

int main(void) {
  check_socketpair(AF_UNIX, SOCK_STREAM);
  puts("AF_UNIX SOCK_STREAM ok");
  check_socketpair(AF_UNIX, SOCK_DGRAM);
  puts("AF_UNIX SOCK_DGRAM ok");
  // WASIX v1 maps IP socket pairs to local socket pairs.
  check_socketpair(AF_INET, SOCK_STREAM);
  puts("AF_INET SOCK_STREAM ok");

  int p[2];
  assert(pipe(p) == 0);
  int ep = watch(p[1], EPOLLOUT);
  expect_event(ep, p[1], EPOLLOUT, 0);
  close(ep);
  close(p[1]);
  close(p[0]);
  puts("pipe ok");
  return 0;
}
