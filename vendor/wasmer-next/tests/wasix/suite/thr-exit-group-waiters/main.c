//#ExpectedStdout: exiting with read and futex waiters
//#ExpectedExitCode: 37

// Exiting while threads block in read and in an untimed futex wait ends the group with
// the exit status and runs no guest handler. thr-atomic-wait-signal has a thread blocked in
// the memory.atomic.wait instruction instead.
// See <https://github.com/wasmerio/wasmer/pull/6984>.
#define _GNU_SOURCE
#include <assert.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <unistd.h>

/* <linux/futex.h> is not part of the sysroot; asm-generic value. */
#define FUTEX_WAIT_PRIVATE 128

static int wait_word;
static atomic_int ready;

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
  atomic_fetch_add(&ready, 1);
  syscall(SYS_futex, &wait_word, FUTEX_WAIT_PRIVATE, 0, 0, 0, 0);
  puts("futex wait returned to guest");
  fflush(stdout);
  _Exit(97);
}

int main(void) {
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
