// A copying fork keeps the parent's signal dispositions: the child runs the
// inherited handler for a signal it raises or the parent sends, and an ignored
// signal stays ignored.
// See <https://github.com/wasmerio/wasmer/pull/6937>.
//#BuildEnv: WASIXCC_WASM_EXCEPTIONS=no
//#Config: raise
//#Args: raise
//#ExpectedStdout: raise: inherited
//#Config: kill
//#Args: kill
//#ExpectedStdout: kill: inherited
//#Config: ignore
//#Args: ignore
//#ExpectedStdout: ignore: inherited

#include <assert.h>
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

static volatile sig_atomic_t calls;

static void handler(int sig) {
  if (sig == SIGUSR1) {
    calls++;
  }
}

static ssize_t read_byte(int fd) {
  char byte;
  ssize_t result;
  do {
    result = read(fd, &byte, 1);
  } while (result == -1 && errno == EINTR);
  return result;
}

int main(int argc, char** argv) {
  assert(argc == 2);
  int from_parent = strcmp(argv[1], "kill") == 0;
  int ignore = strcmp(argv[1], "ignore") == 0;
  assert(signal(SIGUSR1, ignore ? SIG_IGN : handler) != SIG_ERR);

  int ready[2], done[2];
  if (from_parent) {
    assert(pipe(ready) == 0);
    assert(pipe(done) == 0);
  }

  pid_t child = fork();
  assert(child >= 0);
  if (child == 0) {
    if (from_parent) {
      close(ready[0]);
      close(done[1]);
      // The parent sends SIGUSR1 after readiness and closes done to release us.
      assert(write(ready[1], "r", 1) == 1);
      assert(read_byte(done[0]) == 0);
    } else {
      assert(raise(SIGUSR1) == 0);
    }

    if (ignore) {
      struct sigaction action;
      assert(sigaction(SIGUSR1, NULL, &action) == 0);
      assert(action.sa_handler == SIG_IGN);
    } else {
      assert(calls == 1 && "the inherited handler should have run once");
    }
    _exit(0);
  }

  if (from_parent) {
    close(ready[1]);
    close(done[0]);
    assert(read_byte(ready[0]) == 1);
    int result = kill(child, SIGUSR1);
    close(done[1]);
    assert(result == 0);
  }

  int status;
  assert(waitpid(child, &status, 0) == child);
  if (!WIFEXITED(status) || WEXITSTATUS(status) != 0) {
    fprintf(stderr, "%s: unexpected child wait status %#x\n", argv[1], status);
    return 1;
  }
  assert(calls == 0);
  printf("%s: inherited\n", argv[1]);
  return 0;
}
