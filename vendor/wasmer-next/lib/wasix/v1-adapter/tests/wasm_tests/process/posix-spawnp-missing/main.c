//#ExpectedStdout: missing program on PATH: ENOENT

#include <assert.h>
#include <errno.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>

// A PATH search that finds nothing fails with ENOENT, not ENOEXEC.
// See <https://github.com/wasmerio/wasmer/pull/6883>.

extern char** environ;

int main(void) {
  char* args[] = {"wasix-spawn-test-missing", NULL};
  pid_t pid;
  assert(setenv("PATH", "/missing-dir-1:/missing-dir-2", 1) == 0);

  int err = posix_spawnp(&pid, args[0], NULL, NULL, args, environ);
  if (err != ENOENT) {
    fprintf(stderr, "posix_spawnp returned %d, expected ENOENT (%d)\n", err,
            ENOENT);
    return 1;
  }
  puts("missing program on PATH: ENOENT");
  return 0;
}
