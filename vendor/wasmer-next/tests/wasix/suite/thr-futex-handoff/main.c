// Two threads repeatedly pass a token by updating a futex word and waking its peer.
//#ExpectedStdout: handoffs=10000
//#ExpectedExitCode: 0
#define _GNU_SOURCE
#include <errno.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

/* <linux/futex.h> is not part of the sysroot; asm-generic values. */
#define FUTEX_WAIT_PRIVATE 128
#define FUTEX_WAKE_PRIVATE 129

enum { HANDOFFS = 10000 };

static int token;

static void handoff(int first)
{
	const struct timespec timeout = {2, 0};

	for (int turn = first; turn < HANDOFFS; turn += 2) {
		int seen;
		while ((seen = __atomic_load_n(&token, __ATOMIC_ACQUIRE)) != turn) {
			if (syscall(SYS_futex, &token, FUTEX_WAIT_PRIVATE, seen, &timeout, 0, 0) == -1 &&
			    errno != EAGAIN && errno != EINTR) {
				fprintf(stderr, "futex wait failed at handoff %d: %s\n", turn, strerror(errno));
				exit(EXIT_FAILURE);
			}
		}

		__atomic_store_n(&token, turn + 1, __ATOMIC_RELEASE);
		if (syscall(SYS_futex, &token, FUTEX_WAKE_PRIVATE, 1, 0, 0, 0) == -1) {
			fprintf(stderr, "futex wake failed at handoff %d: %s\n", turn, strerror(errno));
			exit(EXIT_FAILURE);
		}
	}
}

static void *worker(void *arg)
{
	(void)arg;
	handoff(1);
	return 0;
}

int main(void)
{
	pthread_t thread;
	int rc = pthread_create(&thread, 0, worker, 0);
	if (rc) {
		fprintf(stderr, "pthread_create: %s\n", strerror(rc));
		return EXIT_FAILURE;
	}

	handoff(0);
	rc = pthread_join(thread, 0);
	if (rc) {
		fprintf(stderr, "pthread_join: %s\n", strerror(rc));
		return EXIT_FAILURE;
	}
	int completed = __atomic_load_n(&token, __ATOMIC_ACQUIRE);
	printf("handoffs=%d\n", completed);
	return completed == HANDOFFS ? 0 : 1;
}
