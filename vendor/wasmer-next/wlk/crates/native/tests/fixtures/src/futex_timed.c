#define _GNU_SOURCE
#include <errno.h>
#include <linux/futex.h>
#include <pthread.h>
#include <semaphore.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

static long elapsed_ms(const struct timespec *start) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return (now.tv_sec - start->tv_sec) * 1000 + (now.tv_nsec - start->tv_nsec) / 1000000;
}

static void deadline(clockid_t clock, struct timespec *ts, long ms) {
    clock_gettime(clock, ts);
    ts->tv_nsec += ms * 1000000;
    ts->tv_sec += ts->tv_nsec / 1000000000;
    ts->tv_nsec %= 1000000000;
}

/* A timed wait must time out no earlier than its deadline and not far after it. */
static const char *window(long ms) {
    return ms >= 40 && ms < 2000 ? "ok" : "bad";
}

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t ready = PTHREAD_COND_INITIALIZER;
static int signalled;

static void *signaller(void *arg) {
    (void)arg;
    usleep(20000);
    pthread_mutex_lock(&lock);
    signalled = 1;
    pthread_cond_signal(&ready);
    pthread_mutex_unlock(&lock);
    return NULL;
}

int main(void) {
    struct timespec start, ts;

    pthread_mutex_lock(&lock);
    clock_gettime(CLOCK_MONOTONIC, &start);
    deadline(CLOCK_REALTIME, &ts, 50);
    int rc = pthread_cond_timedwait(&ready, &lock, &ts);
    printf("cond-realtime=%s %s\n", rc == ETIMEDOUT ? "ETIMEDOUT" : "other", window(elapsed_ms(&start)));

    pthread_condattr_t attr;
    pthread_cond_t mono;
    pthread_condattr_init(&attr);
    pthread_condattr_setclock(&attr, CLOCK_MONOTONIC);
    pthread_cond_init(&mono, &attr);
    clock_gettime(CLOCK_MONOTONIC, &start);
    deadline(CLOCK_MONOTONIC, &ts, 50);
    rc = pthread_cond_timedwait(&mono, &lock, &ts);
    printf("cond-monotonic=%s %s\n", rc == ETIMEDOUT ? "ETIMEDOUT" : "other", window(elapsed_ms(&start)));

    pthread_t thread;
    pthread_create(&thread, NULL, signaller, NULL);
    deadline(CLOCK_REALTIME, &ts, 5000);
    rc = 0;
    while (!signalled && rc == 0) rc = pthread_cond_timedwait(&ready, &lock, &ts);
    pthread_mutex_unlock(&lock);
    pthread_join(thread, NULL);
    printf("cond-signalled=%d rc=%d\n", signalled, rc);

    sem_t sem;
    sem_init(&sem, 0, 0);
    clock_gettime(CLOCK_MONOTONIC, &start);
    deadline(CLOCK_REALTIME, &ts, 50);
    rc = sem_timedwait(&sem, &ts);
    printf("sem-timedwait=%s %s\n", rc == -1 && errno == ETIMEDOUT ? "ETIMEDOUT" : "other",
           window(elapsed_ms(&start)));
    sem_post(&sem);
    printf("sem-posted=%d\n", sem_timedwait(&sem, &ts));

    clock_gettime(CLOCK_MONOTONIC, &start);
    struct timespec nap = {0, 50000000};
    rc = nanosleep(&nap, NULL);
    printf("nanosleep=%d %s\n", rc, window(elapsed_ms(&start)));
    clock_gettime(CLOCK_MONOTONIC, &start);
    deadline(CLOCK_MONOTONIC, &ts, 50);
    rc = clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &ts, NULL);
    printf("clock-nanosleep-abs=%d %s\n", rc, window(elapsed_ms(&start)));

    struct timeval tv;
    struct timespec real;
    gettimeofday(&tv, NULL);
    clock_gettime(CLOCK_REALTIME, &real);
    long skew = (long)(real.tv_sec - tv.tv_sec);
    printf("gettimeofday=%s\n", skew >= 0 && skew <= 2 ? "ok" : "bad");
    time_t now = (time_t)syscall(SYS_time, NULL);
    printf("time=%s\n", now >= tv.tv_sec && now <= tv.tv_sec + 2 ? "ok" : "bad");
    struct timespec raw;
    printf("raw-clock-gettime=%ld\n", syscall(SYS_clock_gettime, CLOCK_MONOTONIC, &raw));

    /* Linux rejects an unaligned futex word before looking at it. */
    static uint32_t words[2];
    long unaligned = syscall(SYS_futex, (char *)words + 1, FUTEX_WAKE_PRIVATE, 1, NULL, NULL, 0);
    printf("futex-unaligned=%ld errno=%s\n", unaligned, errno == EINVAL ? "EINVAL" : "other");
    return 0;
}
