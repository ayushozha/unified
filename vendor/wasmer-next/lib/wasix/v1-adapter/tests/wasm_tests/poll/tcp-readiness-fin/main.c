// Regression coverage for https://github.com/wasmerio/wasmer/pull/6861.
//#ExpectedStdout: TCP read readiness preserves queued bytes through FIN

#include <arpa/inet.h>
#include <errno.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/select.h>
#include <sys/socket.h>
#include <unistd.h>
#include <wasi/api_wasi.h>

#define CHECK(c)                                                              \
  do {                                                                        \
    if (!(c)) {                                                               \
      fprintf(stderr, "line %d: %s (errno=%d %s)\n", __LINE__, #c, errno,     \
              strerror(errno));                                               \
      exit(1);                                                                \
    }                                                                         \
  } while (0)

static void tcp_pair(int* peer, int* receiver) {
  int listener = socket(AF_INET, SOCK_STREAM, 0);
  CHECK(listener >= 0);
  struct sockaddr_in addr = {.sin_family = AF_INET};
  addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
  CHECK(bind(listener, (struct sockaddr*)&addr, sizeof(addr)) == 0);
  socklen_t len = sizeof(addr);
  CHECK(getsockname(listener, (struct sockaddr*)&addr, &len) == 0);
  CHECK(listen(listener, 1) == 0);
  *peer = socket(AF_INET, SOCK_STREAM, 0);
  CHECK(*peer >= 0);
  CHECK(connect(*peer, (struct sockaddr*)&addr, sizeof(addr)) == 0);
  *receiver = accept(listener, NULL, NULL);
  CHECK(*receiver >= 0);
  close(listener);
}

static __wasi_event_fd_readwrite_t read_event(int fd) {
  __wasi_subscription_t sub = {
      .userdata = 42,
      .u = {.tag = __WASI_EVENTTYPE_FD_READ,
            .u = {.fd_read = {.file_descriptor = fd}}}};
  __wasi_event_t ev = {0};
  __wasi_size_t count = 0;
  CHECK(__wasi_poll_oneoff(&sub, &ev, 1, &count) == __WASI_ERRNO_SUCCESS);
  CHECK(count == 1 && ev.userdata == 42 && ev.type == __WASI_EVENTTYPE_FD_READ);
  CHECK(ev.error == __WASI_ERRNO_SUCCESS);
  return ev.fd_readwrite;
}

static void queued_fin(int half_closed) {
  int peer, receiver;
  tcp_pair(&peer, &receiver);
  char buf[8];

  if (half_closed) {
    CHECK(write(receiver, "Q", 1) == 1);
    CHECK(shutdown(receiver, SHUT_WR) == 0);
    CHECK(read(peer, buf, sizeof(buf)) == 1 && buf[0] == 'Q');
    CHECK(read(peer, buf, sizeof(buf)) == 0);
  }

  CHECK(write(peer, "reply", 5) == 5);
  CHECK(shutdown(peer, SHUT_WR) == 0);

  // On FIN the event can carry both hangup and a positive byte count.
  // Wait until FIN is visible without reading any of the queued payload.
  __wasi_event_fd_readwrite_t ev = {0};
  for (int i = 0; i < 1000; ++i) {
    ev = read_event(receiver);
    CHECK(ev.nbytes == 5);
    if (ev.flags & __WASI_EVENTRWFLAGS_FD_READWRITE_HANGUP)
      break;
    usleep(1000);
  }
  CHECK(ev.flags & __WASI_EVENTRWFLAGS_FD_READWRITE_HANGUP);
  struct pollfd p = {.fd = receiver, .events = POLLIN};
  CHECK(poll(&p, 1, 0) == 1 && (p.revents & POLLIN));
  fd_set readable;
  FD_ZERO(&readable);
  FD_SET(receiver, &readable);
  struct timeval timeout = {0};
  CHECK(select(receiver + 1, &readable, NULL, NULL, &timeout) == 1);
  CHECK(FD_ISSET(receiver, &readable));
  CHECK(read_event(receiver).nbytes == 5);
  CHECK(read(receiver, buf, 2) == 2 && memcmp(buf, "re", 2) == 0);
  CHECK(read_event(receiver).nbytes == 3);
  CHECK(read(receiver, buf, sizeof(buf)) == 3 && memcmp(buf, "ply", 3) == 0);
  ev = read_event(receiver);
  CHECK(ev.nbytes == 0 && (ev.flags & __WASI_EVENTRWFLAGS_FD_READWRITE_HANGUP));
  CHECK(read(receiver, buf, sizeof(buf)) == 0);

  if (!half_closed) {
    CHECK(write(receiver, "A", 1) == 1);
    CHECK(read(peer, buf, sizeof(buf)) == 1 && buf[0] == 'A');
  }
  close(receiver);
  close(peer);
}

int main(void) {
  queued_fin(0);
  queued_fin(1);
  puts("TCP read readiness preserves queued bytes through FIN");
  return 0;
}
