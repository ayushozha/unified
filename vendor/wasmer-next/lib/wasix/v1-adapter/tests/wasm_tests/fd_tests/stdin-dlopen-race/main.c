#include <assert.h>
#include <dlfcn.h>
#include <pthread.h>
#include <stdio.h>
#include <unistd.h>

// Adapted from https://github.com/wasmerio/wasmer/pull/6485 for
// https://github.com/wasmerio/wasmer/issues/6472.
static pthread_mutex_t mutex = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t cond = PTHREAD_COND_INITIALIZER;
static int reader_ready;

typedef int (*side_value_t)(void);

static void* reader_thread(void* arg) {
  (void)arg;

  pthread_mutex_lock(&mutex);
  reader_ready = 1;
  pthread_cond_signal(&cond);
  pthread_mutex_unlock(&mutex);

  char byte;
  assert(read(STDIN_FILENO, &byte, 1) == 1);
  assert(byte == 'x');
  return NULL;
}

int main(void) {
  // The C suite's stdin runs out of input. Keep a guest pipe open instead.
  int fds[2];
  assert(pipe(fds) == 0);
  assert(dup2(fds[0], STDIN_FILENO) == STDIN_FILENO);
  assert(close(fds[0]) == 0);

  pthread_t reader;
  assert(pthread_create(&reader, NULL, reader_thread, NULL) == 0);

  pthread_mutex_lock(&mutex);
  while (!reader_ready) pthread_cond_wait(&cond, &mutex);
  pthread_mutex_unlock(&mutex);

  puts("reader_ready");
  fflush(stdout);
  // The reader announces itself immediately before entering the blocking read.
  sleep(1);

  void* handle = dlopen("./libside.so", RTLD_NOW | RTLD_LOCAL);
  if (!handle) {
    fprintf(stderr, "dlopen failed: %s\n", dlerror());
    return 1;
  }
  puts("dlopen_succeeded_after_reader_ready");
  fflush(stdout);

  side_value_t side_value = (side_value_t)dlsym(handle, "side_value");
  if (!side_value) {
    fprintf(stderr, "dlsym failed: %s\n", dlerror());
    return 1;
  }
  printf("side_value=%d\n", side_value());
  fflush(stdout);

  // Only give the reader input after loading and calling the side module.
  assert(write(fds[1], "x", 1) == 1);
  assert(close(fds[1]) == 0);
  assert(pthread_join(reader, NULL) == 0);
  assert(dlclose(handle) == 0);
  puts("sequence_ok");
  return 0;
}
