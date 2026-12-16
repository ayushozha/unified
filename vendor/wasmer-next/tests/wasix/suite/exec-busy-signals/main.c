// A guest that computes without making syscalls still takes signals it handles: a SIGALRM
// handler runs in the middle of a busy loop, which then sees its flag. Fatal signals end a busy
// guest already (exec-busy-kill).
//#Ignored: needs a resumable engine interrupt (docs/architecture/execution.md#busy-guests)
//#ExpectedStdout: alarm handled
#include <signal.h>
#include <stdio.h>
#include <sys/time.h>

static volatile sig_atomic_t alarmed;

static void on_alarm(int sig)
{
	(void)sig;
	alarmed = 1;
}

int main(void)
{
	signal(SIGALRM, on_alarm);
	struct itimerval timer = {{0, 0}, {0, 50 * 1000}};
	setitimer(ITIMER_REAL, &timer, 0);
	while (!alarmed) {
	}
	printf("alarm handled\n");
	return 0;
}
