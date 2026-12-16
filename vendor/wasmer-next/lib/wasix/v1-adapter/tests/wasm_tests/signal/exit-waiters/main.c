// A signal interrupts an untimed atomic wait, which goes on once the handler
// returned. Exiting while threads block in read and in a futex wait keeps
// the exit status and runs no guest handler.
// See <https://github.com/wasmerio/wasmer/pull/6984>.
#include <assert.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <wasi/api_wasix.h>

static int wait_word;
static atomic_int ready;
static atomic_int handled;

static void on_usr1(int sig) {
  (void)sig;
  atomic_store(&handled, 1);
}

static void* signal_waiter(void* arg) {
  pthread_t waiter = *(pthread_t*)arg;
  usleep(50000);
  assert(pthread_kill(waiter, SIGUSR1) == 0);
  for (int i = 0; i < 1000 && !atomic_load(&handled); ++i) {
    usleep(1000);
  }
  if (!atomic_load(&handled)) {
    fputs("signal was not handled during the atomic wait\n", stderr);
    _Exit(96);
  }

  // The interrupted wait resumes after the handler returns.
  for (int i = 0; i < 1000; ++i) {
    if (__builtin_wasm_memory_atomic_notify(&wait_word, 1) == 1) {
      return NULL;
    }
    usleep(1000);
  }
  _Exit(95);
}

static int atomic_signal(void) {
  assert(signal(SIGUSR1, on_usr1) != SIG_ERR);
  pthread_t waiter = pthread_self();
  pthread_t sender;
  assert(pthread_create(&sender, NULL, signal_waiter, &waiter) == 0);
  assert(__builtin_wasm_memory_atomic_wait32(&wait_word, 0, -1LL) == 0);
  assert(pthread_join(sender, NULL) == 0);
  assert(atomic_load(&handled) == 1);
  puts("signal handled before atomic notify");
  return 0;
}

static void unexpected_signal(int sig) {
  (void)sig;
  static const char message[] = "unexpected guest signal handler\n";
  write(STDOUT_FILENO, message, sizeof(message) - 1);
  _Exit(99);
}

static void* blocked_in_read(void* arg) {
  int fd = *(int*)arg;
  char byte;
  atomic_fetch_add(&ready, 1);
  read(fd, &byte, 1);
  puts("read returned to guest");
  fflush(stdout);
  _Exit(98);
}

static void* blocked_in_futex_wait(void* arg) {
  (void)arg;
  static uint32_t word;
  __wasi_option_timestamp_t untimed = {.tag = __WASI_OPTION_NONE};
  __wasi_bool_t woken;
  atomic_fetch_add(&ready, 1);
  (void)__wasi_futex_wait(&word, 0, &untimed, &woken);
  puts("futex wait returned to guest");
  fflush(stdout);
  _Exit(97);
}

static void exit_waiters(void) {
  assert(signal(SIGTERM, unexpected_signal) != SIG_ERR);
  assert(signal(SIGINT, unexpected_signal) != SIG_ERR);
  int fds[2];
  assert(pipe(fds) == 0);

  pthread_t reader, waiter;
  assert(pthread_create(&reader, NULL, blocked_in_read, &fds[0]) == 0);
  assert(pthread_create(&waiter, NULL, blocked_in_futex_wait, NULL) == 0);
  while (atomic_load(&ready) != 2) {
    usleep(1000);
  }
  // Give both threads time to enter their waits.
  usleep(50000);
  puts("exiting with read and futex waiters");
  fflush(stdout);
  _Exit(37);
}

int main(int argc, char** argv) {
  assert(argc == 2);
  if (strcmp(argv[1], "atomic-signal") == 0) return atomic_signal();
  if (strcmp(argv[1], "exit") == 0) exit_waiters();
  return EXIT_FAILURE;
}
