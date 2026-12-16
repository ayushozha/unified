// ITIMER_REAL uses a distinct first delay and reload period for SIGALRM. getitimer reports
// the time until the next expiry, and disarming returns the previous setting and stops delivery.
// See <https://github.com/wasmerio/wasmer/issues/6284>.
//#ExpectedExitCode: 0
#include <errno.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/time.h>
#include <time.h>

static volatile sig_atomic_t ticks;

static void on_alarm(int sig)
{
	(void)sig;
	ticks++;
}

static void sleep_ms(long ms)
{
	struct timespec deadline;
	if (clock_gettime(CLOCK_MONOTONIC, &deadline) == -1) {
		perror("clock_gettime");
		exit(1);
	}
	deadline.tv_sec += ms / 1000;
	deadline.tv_nsec += ms % 1000 * 1000000;
	deadline.tv_sec += deadline.tv_nsec / 1000000000;
	deadline.tv_nsec %= 1000000000;

	int error;
	do {
		error = clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &deadline, NULL);
	} while (error == EINTR);
	if (error) {
		errno = error;
		perror("clock_nanosleep");
		exit(1);
	}
}

static long long microseconds(struct timeval time)
{
	return time.tv_sec * 1000000LL + time.tv_usec;
}

int main(void)
{
	struct sigaction action = {.sa_handler = on_alarm};
	sigemptyset(&action.sa_mask);
	if (sigaction(SIGALRM, &action, NULL) == -1) {
		perror("sigaction");
		return 1;
	}

	const long first = 500000, period = 80000;
	const struct itimerval timer = {.it_value = {0, first}, .it_interval = {0, period}};
	struct itimerval current = {0};
	if (setitimer(ITIMER_REAL, &timer, NULL) == -1 || getitimer(ITIMER_REAL, &current) == -1) {
		perror("arming ITIMER_REAL or reading it back");
		return 1;
	}
	long long left = microseconds(current.it_value);
	long long reload = microseconds(current.it_interval);
	if (left <= period || left > first || reload != period) {
		fprintf(stderr, "after arming: %lld us left, %lld us interval\n", left, reload);
		return 1;
	}

	// Expect five ticks at 500, 580, 660, 740 and 820 ms. Disarm halfway to the next tick.
	sleep_ms(860);
	const struct itimerval off = {0};
	struct itimerval old = timer;
	if (setitimer(ITIMER_REAL, &off, &old) == -1) {
		perror("disarming ITIMER_REAL");
		return 1;
	}
	int delivered = ticks;
	if (delivered < 2 || delivered > 8) {
		fprintf(stderr, "expected 2 to 8 SIGALRM deliveries in 860 ms, got %d\n", delivered);
		return 1;
	}
	left = microseconds(old.it_value);
	reload = microseconds(old.it_interval);
	if (left < 0 || left > period || reload != period) {
		fprintf(stderr, "before disarm: %lld us left, %lld us interval\n", left, reload);
		return 1;
	}
	if (getitimer(ITIMER_REAL, &current) == -1) {
		perror("reading disarmed ITIMER_REAL");
		return 1;
	}
	left = microseconds(current.it_value);
	reload = microseconds(current.it_interval);
	if (left != 0 || reload != 0) {
		fprintf(stderr, "after disarm: %lld us left, %lld us interval\n", left, reload);
		return 1;
	}

	sleep_ms(240);
	int after_disarm = ticks;
	if (after_disarm != delivered) {
		fprintf(stderr, "SIGALRM count changed after disarm: %d to %d\n", delivered, after_disarm);
		return 1;
	}
	return 0;
}
