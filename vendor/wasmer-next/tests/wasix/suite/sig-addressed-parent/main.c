//#BuildEnv: WASIXCC_WASM_EXCEPTIONS=no
//#ExpectedStdout: parent handled SIGUSR1, child exited 23

// A child can signal its parent while the parent waits for it.
// See <https://github.com/wasmerio/wasmer/pull/6984>.
#include <assert.h>
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <sys/wait.h>
#include <unistd.h>

static volatile sig_atomic_t handled;

static void on_usr1(int sig) {
  (void)sig;
  ++handled;
}

int main(void) {
  struct sigaction action = {.sa_handler = on_usr1};
  sigemptyset(&action.sa_mask);
  assert(sigaction(SIGUSR1, &action, NULL) == 0);
  pid_t parent = getpid();
  pid_t child = fork();
  assert(child >= 0);
  if (child == 0) {
    // Give the parent time to enter waitpid before sending the signal.
    usleep(100000);
    assert(kill(parent, SIGUSR1) == 0);
    usleep(100000);
    _exit(handled ? 24 : 23);
  }

  int status;
  pid_t reaped;
  do {
    reaped = waitpid(child, &status, 0);
  } while (reaped == -1 && errno == EINTR);
  assert(reaped == child);
  assert(handled == 1);
  assert(WIFEXITED(status) && WEXITSTATUS(status) == 23);
  puts("parent handled SIGUSR1, child exited 23");
  return 0;
}
