//#ExpectedStdout: reader_ready
//#ExpectedStdout: signal_sent
//#ExpectedStdout: read_errno=EINTR
//#ExpectedStdout: handler_called
//#Config: process-signal:default
//#Args: process-signal

#include <assert.h>
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdio.h>
#include <unistd.h>

// Adapted from https://github.com/wasmerio/wasmer/pull/6485 for
// https://github.com/wasmerio/wasmer/issues/6426.
static pthread_mutex_t mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t cond = PTHREAD_COND_INITIALIZER;
static int reader_ready;
static atomic_int read_returned;
static volatile sig_atomic_t handler_called;
static int read_errno;

static void signal_handler(int sig) {
  (void)sig;
  handler_called = 1;
}

static void* reader_thread(void* arg) {
  (void)arg;

  pthread_mutex_lock(&mutex);
  reader_ready = 1;
  pthread_cond_signal(&cond);
  pthread_mutex_unlock(&mutex);

  char buf[64];
  ssize_t ret = read(STDIN_FILENO, buf, sizeof(buf));
  atomic_store(&read_returned, 1);
  if (ret >= 0) {
    fprintf(stderr, "read unexpectedly succeeded: %zd\n", ret);
    return (void*)1;
  }

  read_errno = errno;
  return NULL;
}

static void send_signal(const pthread_t* reader) {
  pthread_mutex_lock(&mutex);
  while (!reader_ready) pthread_cond_wait(&cond, &mutex);
  pthread_mutex_unlock(&mutex);

  puts("reader_ready");
  fflush(stdout);
  // A signal that arrives before read() only runs the handler. Send again
  // until the read returns.
  for (int tries = 0; !atomic_load(&read_returned); tries++) {
    assert(tries < 100 && "the blocked read was never interrupted");
    if (reader) {
      assert(pthread_kill(*reader, SIGUSR1) == 0);
    } else {
      assert(kill(getpid(), SIGINT) == 0);
    }
    usleep(100 * 1000);
  }
  puts("signal_sent");
  fflush(stdout);
}

static void* signal_process(void* arg) {
  (void)arg;
  sigset_t mask;
  assert(sigemptyset(&mask) == 0);
  assert(sigaddset(&mask, SIGINT) == 0);
  assert(pthread_sigmask(SIG_BLOCK, &mask, NULL) == 0);
  send_signal(NULL);
  return NULL;
}

int main(int argc, char** argv) {
  (void)argv;
  bool process_signal = argc > 1;

  // The C suite's stdin runs out of input. Keep a guest pipe open instead.
  int fds[2];
  assert(pipe(fds) == 0);
  assert(dup2(fds[0], STDIN_FILENO) == STDIN_FILENO);
  assert(close(fds[0]) == 0);

  struct sigaction sa = {.sa_handler = signal_handler};
  assert(sigemptyset(&sa.sa_mask) == 0);
  assert(sigaction(process_signal ? SIGINT : SIGUSR1, &sa, NULL) == 0);

  void* result;
  pthread_t thread;
  if (process_signal) {
    // Issue #6426 sends SIGINT to the process with its main thread reading.
    assert(pthread_create(&thread, NULL, signal_process, NULL) == 0);
    result = reader_thread(NULL);
    assert(pthread_join(thread, NULL) == 0);
  } else {
    assert(pthread_create(&thread, NULL, reader_thread, NULL) == 0);
    send_signal(&thread);
    assert(pthread_join(thread, &result) == 0);
  }
  assert(close(fds[1]) == 0);
  if (result != NULL) return 1;

  if (read_errno != EINTR) {
    fprintf(stderr, "expected EINTR, got %d\n", read_errno);
    return 1;
  }
  puts("read_errno=EINTR");

  if (!handler_called) {
    fprintf(stderr, "signal handler was not called\n");
    return 1;
  }
  puts("handler_called");
  return 0;
}
