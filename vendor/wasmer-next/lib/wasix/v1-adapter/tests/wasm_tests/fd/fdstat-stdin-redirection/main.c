// stdin's fdstat follows what is on it, not the slot: piped or redirected
// input must not look like a terminal to isatty.
// Originally reported: https://github.com/wasmerio/wasmer/pull/6699
//#Stdin: x
//#ExpectedStdout: ok
#include <assert.h>
#include <fcntl.h>
#include <stdio.h>
#include <unistd.h>
#include <wasi/api.h>

static void check_stdin_type(__wasi_filetype_t type) {
  __wasi_fdstat_t stat;
  assert(__wasi_fd_fdstat_get(STDIN_FILENO, &stat) == 0);
  assert(stat.fs_filetype == type);
  assert(isatty(STDIN_FILENO) == 0);
}

int main(void) {
  // The host input stream keeps its legacy regular-file fdstat shape.
  check_stdin_type(__WASI_FILETYPE_REGULAR_FILE);
  char byte;
  assert(read(STDIN_FILENO, &byte, 1) == 1 && byte == 'x');

  // WASIX v1 has no FIFO filetype: a guest pipe on stdin reports what a host
  // input pipe does.
  int fds[2];
  assert(pipe(fds) == 0);
  assert(dup2(fds[0], STDIN_FILENO) == STDIN_FILENO);
  check_stdin_type(__WASI_FILETYPE_REGULAR_FILE);
  assert(close(fds[0]) == 0);
  assert(close(fds[1]) == 0);

  int file = open("stdin-file", O_CREAT | O_RDONLY, 0600);
  assert(file >= 0);
  assert(dup2(file, STDIN_FILENO) == STDIN_FILENO);
  check_stdin_type(__WASI_FILETYPE_REGULAR_FILE);
  assert(close(file) == 0);
  assert(unlink("stdin-file") == 0);
  puts("ok");
  return 0;
}
