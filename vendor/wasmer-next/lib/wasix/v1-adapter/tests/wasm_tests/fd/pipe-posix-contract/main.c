#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

// POSIX pipe contract from https://github.com/wasmerio/wasmer/pull/6299
// (https://github.com/wasmerio/wasmer/issues/6148): bounded capacity, EAGAIN,
// PIPE_BUF atomicity, EPIPE/SIGPIPE, EOF after close and dup2 redirection.

// The WASIX v1 libc hides PIPE_BUF (`__wasilibc_unmodified_upstream`); the
// kernel's limit is Linux's 4096.
#ifndef PIPE_BUF
#define PIPE_BUF 4096
#endif

enum { DEFAULT_PIPE_CAPACITY = 64 * 1024 };

static void set_nonblocking(int fd) {
  int flags = fcntl(fd, F_GETFL, 0);
  assert(flags != -1);
  assert(fcntl(fd, F_SETFL, flags | O_NONBLOCK) == 0);
}

static void check_nonblocking_pipe(void) {
  int fds[2];
  assert(pipe(fds) == 0);
  set_nonblocking(fds[0]);
  set_nonblocking(fds[1]);

  char data[PIPE_BUF];
  ssize_t result = read(fds[0], data, 1);
  assert(result == -1 && errno == EAGAIN);
  puts("empty nonblocking read: EAGAIN");

  // Issue #6148 used single-byte writes. Bound the loop even on a regression.
  int filled = 0;
  errno = 0;
  while (filled <= DEFAULT_PIPE_CAPACITY) {
    result = write(fds[1], "x", 1);
    if (result != 1) {
      break;
    }
    ++filled;
  }
  int write_error = errno;
  printf("single-byte fill: %d bytes, next write=%zd errno=%d\n", filled,
         result, write_error);
  assert(result == -1 && write_error == EAGAIN);
  assert(filled == DEFAULT_PIPE_CAPACITY);

  // Leave room for a small write but too little for a PIPE_BUF write.
  assert(read(fds[0], data, PIPE_BUF / 2) == PIPE_BUF / 2);
  memset(data, 'y', sizeof(data));
  result = write(fds[1], data, sizeof(data));
  assert(result == -1 && errno == EAGAIN);
  puts("PIPE_BUF write with half that much room: EAGAIN");

  assert(write(fds[1], "z", 1) == 1);
  puts("one-byte write after drain: succeeded");

  // Make exactly PIPE_BUF bytes free. A partial write on EAGAIN would
  // leave less room and make the retry fail.
  assert(read(fds[0], data, PIPE_BUF / 2 + 1) == PIPE_BUF / 2 + 1);
  memset(data, 'y', sizeof(data));
  assert(write(fds[1], data, sizeof(data)) == sizeof(data));
  puts("PIPE_BUF retry with exactly enough room: succeeded");
  assert(close(fds[0]) == 0);
  assert(close(fds[1]) == 0);
}

static volatile sig_atomic_t sigpipe_witnessed;

static void handle_sigpipe(int sig) {
  if (sig == SIGPIPE) {
    sigpipe_witnessed = 1;
  }
}

static void check_broken_pipe(void) {
  int fds[2];
  assert(pipe(fds) == 0);
  set_nonblocking(fds[1]);
  assert(close(fds[0]) == 0);

  assert(signal(SIGPIPE, handle_sigpipe) != SIG_ERR);
  ssize_t result = write(fds[1], "x", 1);
  assert(result == -1 && errno == EPIPE);
  assert(sigpipe_witnessed == 1);
  puts("closed reader with handler: EPIPE and SIGPIPE");

  assert(signal(SIGPIPE, SIG_IGN) != SIG_ERR);
  result = write(fds[1], "x", 1);
  assert(result == -1 && errno == EPIPE);
  puts("closed reader with SIGPIPE ignored: EPIPE");

  assert(signal(SIGPIPE, SIG_DFL) != SIG_ERR);
  assert(close(fds[1]) == 0);
}

static void check_dup2_and_eof(void) {
  int fds[2];
  assert(pipe(fds) == 0);
  int saved_stdout = dup(STDOUT_FILENO);
  assert(saved_stdout != -1);
  assert(fflush(stdout) == 0);
  assert(dup2(fds[1], STDOUT_FILENO) == STDOUT_FILENO);
  assert(close(fds[1]) == 0);
  assert(printf("piped") == 5);
  assert(fflush(stdout) == 0);
  assert(dup2(saved_stdout, STDOUT_FILENO) == STDOUT_FILENO);
  assert(close(saved_stdout) == 0);

  set_nonblocking(fds[0]);
  char data[6];
  assert(read(fds[0], data, sizeof(data)) == 5);
  assert(memcmp(data, "piped", 5) == 0);
  assert(read(fds[0], data, sizeof(data)) == 0);
  assert(close(fds[0]) == 0);
  puts("dup2 redirected stdout: queued data survived close, then EOF");
}

int main(void) {
  check_nonblocking_pipe();
  check_broken_pipe();
  check_dup2_and_eof();
  return 0;
}
