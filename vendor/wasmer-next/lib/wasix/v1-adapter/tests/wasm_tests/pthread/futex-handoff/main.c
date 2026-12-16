#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wasi/api_wasix.h>

enum { HANDOFFS = 10000 };

static uint32_t token;

static void handoff(uint32_t first) {
  const __wasi_option_timestamp_t timeout = {
      .tag = __WASI_OPTION_SOME,
      .u.some = 2000000000,
  };

  for (uint32_t turn = first; turn < HANDOFFS; turn += 2) {
    uint32_t seen;
    while ((seen = __atomic_load_n(&token, __ATOMIC_ACQUIRE)) != turn) {
      __wasi_bool_t woken;
      __wasi_errno_t rc = __wasi_futex_wait(&token, seen, &timeout, &woken);
      if (rc || !woken) {
        fprintf(stderr, "futex wait failed at handoff %u (errno=%u)\n", turn,
                rc ? rc : __WASI_ERRNO_TIMEDOUT);
        exit(EXIT_FAILURE);
      }
    }

    __atomic_store_n(&token, turn + 1, __ATOMIC_RELEASE);
    __wasi_bool_t woken;
    __wasi_errno_t rc = __wasi_futex_wake(&token, &woken);
    if (rc) {
      fprintf(stderr, "futex wake failed at handoff %u (errno=%u)\n", turn, rc);
      exit(EXIT_FAILURE);
    }
  }
}

static void* worker(void* arg) {
  (void)arg;
  handoff(1);
  return NULL;
}

int main(void) {
  pthread_t thread;
  int rc = pthread_create(&thread, NULL, worker, NULL);
  if (rc) {
    fprintf(stderr, "pthread_create: %s\n", strerror(rc));
    return EXIT_FAILURE;
  }

  handoff(0);
  rc = pthread_join(thread, NULL);
  if (rc) {
    fprintf(stderr, "pthread_join: %s\n", strerror(rc));
    return EXIT_FAILURE;
  }
  return __atomic_load_n(&token, __ATOMIC_ACQUIRE) == HANDOFFS ? 0 : 1;
}
