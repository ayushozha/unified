// waitpid preserves normal child exit codes above the WASIX errno range.
// See <https://github.com/wasmerio/wasmer/issues/7172>.
//#BuildEnv: WASIXCC_WASM_EXCEPTIONS=no

#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <unistd.h>

int main(void) {
  const int codes[] = {78, 79, 80, 100, 126, 127, 128, 200, 255};

  for (size_t i = 0; i < sizeof(codes) / sizeof(codes[0]); i++) {
    pid_t pid = fork();
    if (pid < 0) {
      perror("fork");
      return EXIT_FAILURE;
    }
    if (pid == 0) {
      _Exit(codes[i]);
    }

    int status;
    if (waitpid(pid, &status, 0) != pid) {
      perror("waitpid");
      return EXIT_FAILURE;
    }
    if (!WIFEXITED(status) || WEXITSTATUS(status) != codes[i]) {
      fprintf(stderr, "expected child exit %d, got %d (wait status %#x)\n",
              codes[i], WIFEXITED(status) ? WEXITSTATUS(status) : -1,
              (unsigned int)status);
      return EXIT_FAILURE;
    }
  }

  return EXIT_SUCCESS;
}
