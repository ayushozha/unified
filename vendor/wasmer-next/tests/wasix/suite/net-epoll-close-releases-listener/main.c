// Closing an epoll instance and the listener it watches, without
// EPOLL_CTL_DEL and in either order, or exiting with both open, frees the
// listener's port.
// See <https://github.com/wasmerio/wasmer/pull/7091>.
//#BuildEnv: WASIXCC_WASM_EXCEPTIONS=no
//#Config: close
//#Args: close
//#ExpectedStdout: 0
//#Config: exit
//#Args: exit
//#ExpectedStdout: 0
#include <arpa/inet.h>
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include <sys/epoll.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

static int open_listener(struct sockaddr_in* addr) {
  int listener = socket(AF_INET, SOCK_STREAM, 0);
  assert(listener >= 0);
  assert(bind(listener, (struct sockaddr*)addr, sizeof(*addr)) == 0);
  assert(listen(listener, 1) == 0);
  socklen_t addr_len = sizeof(*addr);
  assert(getsockname(listener, (struct sockaddr*)addr, &addr_len) == 0);
  assert(addr->sin_port != 0);
  return listener;
}

static int watch_listener(int listener) {
  int ep = epoll_create1(0);
  assert(ep >= 0);
  struct epoll_event event = {.events = EPOLLIN, .data.fd = listener};
  assert(epoll_ctl(ep, EPOLL_CTL_ADD, listener, &event) == 0);
  return ep;
}

static void close_both(struct sockaddr_in* addr) {
  for (int round = 0; round < 3; round++) {
    int listener = open_listener(addr);
    int ep = watch_listener(listener);
    // In either order, the next round must be able to listen on the same port.
    if (round % 2 == 0) {
      assert(close(ep) == 0);
      assert(close(listener) == 0);
    } else {
      assert(close(listener) == 0);
      assert(close(ep) == 0);
    }
  }
}

static void exit_with_both(struct sockaddr_in* addr) {
  int channel[2];
  assert(pipe(channel) == 0);
  pid_t pid = fork();
  assert(pid >= 0);
  if (pid == 0) {
    assert(close(channel[0]) == 0);
    int listener = open_listener(addr);
    watch_listener(listener);
    assert(write(channel[1], &addr->sin_port, sizeof(addr->sin_port)) == sizeof(addr->sin_port));
    _exit(0);
  }

  assert(close(channel[1]) == 0);
  int status = 0;
  assert(waitpid(pid, &status, 0) == pid);
  assert(WIFEXITED(status) && WEXITSTATUS(status) == 0);
  assert(read(channel[0], &addr->sin_port, sizeof(addr->sin_port)) == sizeof(addr->sin_port));
  assert(addr->sin_port != 0);
  assert(close(channel[0]) == 0);
  assert(close(open_listener(addr)) == 0);
}

int main(int argc, char** argv) {
  assert(argc == 2);
  struct sockaddr_in addr = {.sin_family = AF_INET,
                             .sin_addr.s_addr = htonl(INADDR_LOOPBACK)};
  if (strcmp(argv[1], "close") == 0) {
    close_both(&addr);
  } else {
    assert(strcmp(argv[1], "exit") == 0);
    exit_with_both(&addr);
  }
  printf("0");
  return 0;
}
