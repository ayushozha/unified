//#ExpectedStdout: stream TCP writev returns a partial count
// writev returns the bytes already sent when a later iovec only partly fits.
// See https://github.com/wasmerio/wasmer/issues/6785.

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <unistd.h>

static char tail[256 * 1024];

int main(void) {
  int listener = socket(AF_INET, SOCK_STREAM, 0);
  if (listener < 0) {
    perror("socket(listener)");
    return 1;
  }

  struct sockaddr_in addr;
  memset(&addr, 0, sizeof(addr));
  addr.sin_family = AF_INET;
  addr.sin_port = htons(0);
  if (inet_pton(AF_INET, "127.0.0.1", &addr.sin_addr) != 1) {
    fprintf(stderr, "inet_pton failed\n");
    close(listener);
    return 1;
  }

  if (bind(listener, (struct sockaddr*)&addr, sizeof(addr)) != 0) {
    perror("bind(listener)");
    close(listener);
    return 1;
  }

  if (listen(listener, 1) != 0) {
    perror("listen(listener)");
    close(listener);
    return 1;
  }

  socklen_t len = sizeof(addr);
  if (getsockname(listener, (struct sockaddr*)&addr, &len) != 0) {
    perror("getsockname(listener)");
    close(listener);
    return 1;
  }

  int client = socket(AF_INET, SOCK_STREAM, 0);
  if (client < 0) {
    perror("socket(client)");
    close(listener);
    return 1;
  }

  if (connect(client, (struct sockaddr*)&addr, sizeof(addr)) != 0) {
    perror("connect(client)");
    close(client);
    close(listener);
    return 1;
  }

  int server = accept(listener, NULL, NULL);
  if (server < 0) {
    perror("accept(server)");
    close(client);
    close(listener);
    return 1;
  }
  close(listener);

  if (fcntl(client, F_SETFL, O_NONBLOCK) != 0) {
    perror("fcntl(O_NONBLOCK)");
    close(client);
    close(server);
    return 1;
  }

  struct iovec iov[2] = {
      {.iov_base = "hello", .iov_len = 5},
      {.iov_base = tail, .iov_len = sizeof(tail)},
  };
  // With the peer left unread, only part of the second iovec fits.
  ssize_t written = writev(client, iov, 2);
  if (written <= 5 || (size_t)written >= 5 + sizeof(tail)) {
    fprintf(stderr, "expected a partial writev count, got %zd errno=%d (%s)\n",
            written, errno, strerror(errno));
    close(client);
    close(server);
    return 1;
  }

  close(client);
  close(server);
  puts("stream TCP writev returns a partial count");
  return 0;
}
