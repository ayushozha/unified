// Preserve IPV6_V6ONLY through UDP bind and through the implicit binds in connect and sendto.
// See <https://github.com/wasmerio/wasmer/pull/6989>.
//#MinimalLibc: v2026-06-18.1
//#Config: bind-v6only
//#Args: bind-v6only
//#ExpectedStdout: bind-v6only: ok
//#Config: bind-dual-stack
//#Args: bind-dual-stack
//#ExpectedStdout: bind-dual-stack: ok
//#Config: autobind-connect
//#Args: autobind-connect
//#ExpectedStdout: autobind-connect: ok
//#Config: autobind-sendto
//#Args: autobind-sendto
//#ExpectedStdout: autobind-sendto: ok

#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#define CHECK(condition)                                                      \
  do {                                                                        \
    if (!(condition)) {                                                       \
      fprintf(stderr, "line %d: %s (errno=%d %s)\n", __LINE__, #condition,    \
              errno, strerror(errno));                                        \
      exit(EXIT_FAILURE);                                                     \
    }                                                                         \
  } while (0)

static int udp_socket(int family) {
  int fd = socket(family, SOCK_DGRAM, 0);
  CHECK(fd >= 0);
  return fd;
}

static void set_only_v6(int fd, int value) {
  CHECK(setsockopt(fd, IPPROTO_IPV6, IPV6_V6ONLY, &value, sizeof(value)) == 0);
}

static int expect_only_v6(int fd, int expected) {
  int value = -1;
  socklen_t len = sizeof(value);
  if (getsockopt(fd, IPPROTO_IPV6, IPV6_V6ONLY, &value, &len) < 0) {
    perror("getsockopt(IPV6_V6ONLY)");
    return 0;
  }
  if (len != sizeof(value) || value != expected) {
    fprintf(stderr, "IPV6_V6ONLY: expected %d, got %d (length %u)\n", expected,
            value, (unsigned)len);
    return 0;
  }
  return 1;
}

static struct sockaddr_in6 socket_name(int fd) {
  struct sockaddr_in6 addr = {0};
  socklen_t len = sizeof(addr);
  CHECK(getsockname(fd, (struct sockaddr*)&addr, &len) == 0);
  CHECK(len == sizeof(addr) && addr.sin6_family == AF_INET6);
  CHECK(addr.sin6_port != 0);
  return addr;
}

static int check_bound(int fd, int only_v6, int connected) {
  struct sockaddr_in6 local = socket_name(fd);
  if (!connected) {
    CHECK(IN6_IS_ADDR_UNSPECIFIED(&local.sin6_addr));
  }
  struct sockaddr_in addr4 = {
      .sin_family = AF_INET,
      .sin_port = local.sin6_port,
      .sin_addr.s_addr = htonl(INADDR_LOOPBACK),
  };
  int fd4 = udp_socket(AF_INET);
  int result = bind(fd4, (const struct sockaddr*)&addr4, sizeof(addr4));
  int bind_errno = errno;
  int co_bind_ok = only_v6 ? result == 0 : result == -1 && bind_errno == EADDRINUSE;
  if (!co_bind_ok) {
    fprintf(stderr, "IPv4 co-bind with IPV6_V6ONLY=%d: %s\n", only_v6,
            result == 0 ? "unexpected success" : strerror(bind_errno));
  }
  int mapped_ok = 1;
  if (connected && co_bind_ok) {
    // connect can select ::1 as the local address, so co-bind alone is insufficient.
    struct sockaddr_in6 mapped = {
        .sin6_family = AF_INET6,
        .sin6_port = addr4.sin_port,
    };
    CHECK(inet_pton(AF_INET6, "::ffff:127.0.0.1", &mapped.sin6_addr) == 1);
    result = sendto(fd, "x", 1, 0, (const struct sockaddr*)&mapped, sizeof(mapped));
    mapped_ok = result == -1 && errno == ENETUNREACH;
    if (!mapped_ok) {
      fprintf(stderr, "IPv4-mapped send after connect: %s\n",
              result >= 0 ? "unexpected success" : strerror(errno));
    }
  }
  close(fd4);
  return expect_only_v6(fd, only_v6) && co_bind_ok && mapped_ok;
}

static void autobind(int fd, int use_connect) {
  int receiver = udp_socket(AF_INET6);
  struct sockaddr_in6 peer = {
      .sin6_family = AF_INET6,
      .sin6_addr = IN6ADDR_LOOPBACK_INIT,
  };
  CHECK(bind(receiver, (const struct sockaddr*)&peer, sizeof(peer)) == 0);
  peer = socket_name(receiver);
  if (use_connect) {
    CHECK(connect(fd, (const struct sockaddr*)&peer, sizeof(peer)) == 0);
  } else {
    CHECK(sendto(fd, "x", 1, 0, (const struct sockaddr*)&peer, sizeof(peer)) == 1);
  }
  close(receiver);
}

int main(int argc, char** argv) {
  CHECK(argc == 2);
  int fd = udp_socket(AF_INET6);
  int only_v6 = strcmp(argv[1], "bind-dual-stack") != 0;
  set_only_v6(fd, 1);
  if (!only_v6) {
    set_only_v6(fd, 0);
  }

  int connected = !strcmp(argv[1], "autobind-connect");
  if (connected) {
    autobind(fd, 1);
  } else if (!strcmp(argv[1], "autobind-sendto")) {
    autobind(fd, 0);
  } else {
    CHECK(!strcmp(argv[1], "bind-v6only") || !only_v6);
    struct sockaddr_in6 addr = {
        .sin6_family = AF_INET6,
        .sin6_addr = IN6ADDR_ANY_INIT,
    };
    CHECK(bind(fd, (const struct sockaddr*)&addr, sizeof(addr)) == 0);
  }

  int ok = check_bound(fd, only_v6, connected);
  close(fd);
  if (!ok) {
    return EXIT_FAILURE;
  }
  printf("%s: ok\n", argv[1]);
  return EXIT_SUCCESS;
}
