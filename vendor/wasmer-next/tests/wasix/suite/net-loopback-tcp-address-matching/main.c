// Loopback TCP address matching: a wildcard bind stays a wildcard and conflicts with a
// specific bind on its port in either order, distinct addresses share a port, a connection
// reaches only the exact or wildcard listener, and connected sockets report concrete names.
// See <https://github.com/wasmerio/wasmer/pull/6985>.
//#Config: wildcard
//#Args: wildcard
//#Config: specific
//#Args: specific

#include <arpa/inet.h>
#include <errno.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#define CHECK(condition)                                                     \
  do {                                                                       \
    if (!(condition)) {                                                      \
      fprintf(stderr, "%s:%d: %s (errno=%d %s)\n", __FILE__, __LINE__,       \
              #condition, errno, strerror(errno));                           \
      exit(1);                                                               \
    }                                                                        \
  } while (0)

static struct sockaddr_in address(const char* ip, in_port_t port) {
  struct sockaddr_in addr = {.sin_family = AF_INET, .sin_port = port};
  CHECK(inet_pton(AF_INET, ip, &addr.sin_addr) == 1);
  return addr;
}

static int stream(void) {
  int fd = socket(AF_INET, SOCK_STREAM, 0);
  CHECK(fd >= 0);
  return fd;
}

static int bind_to(int fd, const struct sockaddr_in* addr) {
  return bind(fd, (const struct sockaddr*)addr, sizeof(*addr));
}

static int connect_to(int fd, const struct sockaddr_in* addr) {
  return connect(fd, (const struct sockaddr*)addr, sizeof(*addr));
}

static struct sockaddr_in socket_name(int fd, int peer) {
  struct sockaddr_in addr = {0};
  socklen_t len = sizeof(addr);
  int result = peer ? getpeername(fd, (struct sockaddr*)&addr, &len)
                    : getsockname(fd, (struct sockaddr*)&addr, &len);
  CHECK(result == 0 && addr.sin_family == AF_INET);
  return addr;
}

static int same_address(struct sockaddr_in a, struct sockaddr_in b) {
  return a.sin_port == b.sin_port && a.sin_addr.s_addr == b.sin_addr.s_addr;
}

static void expect_conflict(const struct sockaddr_in* addr) {
  int fd = stream();
  CHECK(bind_to(fd, addr) == -1 && errno == EADDRINUSE);
  close(fd);
}

static int ready(int listener) {
  struct pollfd pfd = {.fd = listener, .events = POLLIN};
  int result = poll(&pfd, 1, 100);
  CHECK(result >= 0 && (pfd.revents & ~POLLIN) == 0);
  return (pfd.revents & POLLIN) != 0;
}

static void wildcard_listener(void) {
  int listener = stream();
  struct sockaddr_in wildcard = address("0.0.0.0", 0);
  CHECK(bind_to(listener, &wildcard) == 0);
  struct sockaddr_in bound = socket_name(listener, 0);
  CHECK(bound.sin_addr.s_addr == wildcard.sin_addr.s_addr && bound.sin_port != 0);

  struct sockaddr_in destination = address("127.0.0.42", bound.sin_port);
  expect_conflict(&destination);
  CHECK(listen(listener, 2) == 0);
  CHECK(same_address(socket_name(listener, 0), bound));
  expect_conflict(&destination);

  int client = stream();
  CHECK(bind_to(client, &wildcard) == 0);
  struct sockaddr_in client_bound = socket_name(client, 0);
  CHECK(client_bound.sin_addr.s_addr == wildcard.sin_addr.s_addr);
  CHECK(client_bound.sin_port != 0 && client_bound.sin_port != bound.sin_port);
  CHECK(connect_to(client, &destination) == 0);
  struct sockaddr_in client_local = socket_name(client, 0);
  CHECK(client_local.sin_addr.s_addr != wildcard.sin_addr.s_addr);
  CHECK(client_local.sin_port == client_bound.sin_port);
  CHECK(same_address(socket_name(client, 1), destination));
  expect_conflict(&client_local);

  CHECK(ready(listener));
  struct sockaddr_in peer = {0};
  socklen_t peer_len = sizeof(peer);
  int accepted = accept(listener, (struct sockaddr*)&peer, &peer_len);
  CHECK(accepted >= 0);
  CHECK(peer.sin_family == AF_INET && same_address(peer, client_local));
  CHECK(same_address(socket_name(accepted, 0), destination));
  CHECK(same_address(socket_name(accepted, 1), client_local));
  CHECK(connect_to(client, &destination) == -1 && errno == EISCONN);
  CHECK(!ready(listener));

  close(accepted);
  close(client);
  close(listener);
}

static void specific_listeners(void) {
  int first = stream(), second = stream();
  struct sockaddr_in first_addr = address("127.0.0.1", 0);
  CHECK(bind_to(first, &first_addr) == 0);
  first_addr = socket_name(first, 0);
  CHECK(first_addr.sin_port != 0);

  struct sockaddr_in wildcard = address("0.0.0.0", first_addr.sin_port);
  expect_conflict(&wildcard);
  struct sockaddr_in second_addr = address("127.0.0.2", first_addr.sin_port);
  CHECK(bind_to(second, &second_addr) == 0);
  CHECK(listen(first, 2) == 0 && listen(second, 2) == 0);
  expect_conflict(&wildcard);

  int client = stream();
  CHECK(connect_to(client, &second_addr) == 0);
  CHECK(socket_name(client, 0).sin_port != 0);
  CHECK(ready(second) && !ready(first));
  int accepted = accept(second, NULL, NULL);
  CHECK(accepted >= 0);
  CHECK(same_address(socket_name(accepted, 0), second_addr));

  int missing_client = stream();
  struct sockaddr_in missing = address("127.0.0.3", first_addr.sin_port);
  CHECK(connect_to(missing_client, &missing) == -1 && errno == ECONNREFUSED);
  CHECK(!ready(first) && !ready(second));

  close(missing_client);
  close(accepted);
  close(client);
  close(second);
  close(first);
}

int main(int argc, char** argv) {
  CHECK(argc == 2);
  if (strcmp(argv[1], "wildcard") == 0) {
    wildcard_listener();
  } else {
    CHECK(strcmp(argv[1], "specific") == 0);
    specific_listeners();
  }
  return 0;
}
