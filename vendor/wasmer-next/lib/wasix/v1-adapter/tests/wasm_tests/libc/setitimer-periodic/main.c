// setitimer(ITIMER_REAL) with it_value == it_interval: periodic SIGALRM at the
// requested nanosecond-derived period, and an all-zero setting disarms.
// The v1 libc passes only it_interval to the adapter, so this fixture sets
// both fields to the same value.
// See <https://github.com/wasmerio/wasmer/issues/6284>.
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/time.h>
#include <time.h>

static volatile sig_atomic_t signals;

static void on_alarm(int sig) {
  if (sig == SIGALRM)
    ++signals;
}

static long long monotonic_ms(void) {
  struct timespec now;
  if (clock_gettime(CLOCK_MONOTONIC, &now) != 0) {
    perror("clock_gettime");
    exit(1);
  }
  return (long long)now.tv_sec * 1000 + now.tv_nsec / 1000000;
}

static void sleep_ms(long ms) {
  long long deadline = monotonic_ms() + ms;
  // The v1 libc does not write the remaining time when interrupted.
  for (long long left = ms; left > 0; left = deadline - monotonic_ms()) {
    struct timespec delay = {.tv_sec = left / 1000,
                             .tv_nsec = left % 1000 * 1000000};
    if (nanosleep(&delay, NULL) != 0 && errno != EINTR) {
      perror("nanosleep");
      exit(1);
    }
  }
}

// Sets it_value and it_interval to period_ms; 0 disarms.
static void arm_timer(long period_ms) {
  struct timeval period = {.tv_sec = period_ms / 1000,
                           .tv_usec = period_ms % 1000 * 1000};
  struct itimerval timer = {.it_interval = period, .it_value = period};
  if (setitimer(ITIMER_REAL, &timer, NULL) != 0) {
    perror("setitimer");
    exit(1);
  }
}

int main(void) {
  struct sigaction action = {.sa_handler = on_alarm};
  sigemptyset(&action.sa_mask);
  if (sigaction(SIGALRM, &action, NULL) == -1) {
    perror("sigaction");
    return 1;
  }

  arm_timer(80);
  // Expiries fall on the 80 ms grid; disarm between two of them.
  sleep_ms(440);
  int delivered = signals;
  if (delivered < 2 || delivered > 8) {
    fprintf(stderr, "expected 2 to 8 SIGALRM deliveries in 440 ms, got %d\n",
            delivered);
    return 1;
  }

  arm_timer(0);
  int count = signals;
  sleep_ms(240);
  int after_disarm = signals;
  if (after_disarm != count) {
    fprintf(stderr, "SIGALRM count changed after disarm: %d to %d\n", count,
            after_disarm);
    return 1;
  }
  return 0;
}
