// pthread_kill interrupts an empty pipe read and runs the handler on the reader.
//#ExpectedStdout: read -1 EINTR
//#ExpectedStdout: handler ran on reader
//#ExpectedExitCode: 0
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <unistd.h>

static atomic_int ready, read_returned;
static _Thread_local volatile sig_atomic_t handled;
static ssize_t read_result;
static int read_errno, reader_handled;

static void handler(int sig)
{
	handled = sig;
}

static void *reader(void *arg)
{
	int fd = *(int *)arg;
	char c;
	atomic_store(&ready, 1);
	read_result = read(fd, &c, 1);
	read_errno = errno;
	reader_handled = handled == SIGUSR1;
	atomic_store(&read_returned, 1);
	return 0;
}

int main(void)
{
	struct sigaction sa = {.sa_handler = handler};
	if (sigemptyset(&sa.sa_mask) || sigaction(SIGUSR1, &sa, 0)) return 1;
	int fds[2];
	if (pipe(fds)) return 1;

	pthread_t thread;
	if (pthread_create(&thread, 0, reader, &fds[0])) return 1;
	for (int tries = 0; !atomic_load(&ready); tries++) {
		if (tries == 100) {
			fputs("reader did not start\n", stderr);
			return 1;
		}
		usleep(100000);
	}

	// A signal delivered before read only runs the handler. Retry until the read returns.
	for (int tries = 0; !atomic_load(&read_returned); tries++) {
		if (tries == 100) {
			fputs("blocked read was never interrupted\n", stderr);
			return 1;
		}
		if (pthread_kill(thread, SIGUSR1)) return 1;
		usleep(100000);
	}
	if (pthread_join(thread, 0) || close(fds[0]) || close(fds[1])) return 1;

	printf("read %zd %s\n", read_result, read_errno == EINTR ? "EINTR" : "?");
	puts(reader_handled && !handled ? "handler ran on reader" : "handler thread mismatch");
	return 0;
}
