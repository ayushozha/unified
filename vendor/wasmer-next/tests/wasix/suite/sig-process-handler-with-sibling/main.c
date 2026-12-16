// A handler the main thread installs belongs to the whole process. A sibling thread that takes
// the signal, sent to it or to a process whose main thread blocks it, must run that handler,
// not the default action, which would terminate the process.
// See <https://github.com/wasmerio/wasmer/pull/6883>.
//#ExpectedStdout: handled SIGUSR1 with a sibling thread running

#include <assert.h>
#include <pthread.h>
#include <sched.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <unistd.h>

static _Thread_local int is_sibling;
static atomic_int ready;
static atomic_int done;
static atomic_int handled;
static atomic_int handled_on_sibling;

static void on_signal(int sig)
{
	if (sig != SIGUSR1)
		return;
	if (is_sibling)
		atomic_fetch_add(&handled_on_sibling, 1);
	atomic_fetch_add(&handled, 1);
}

static void wait_handled(int count)
{
	while (atomic_load(&handled) < count)
		sched_yield();
}

static void *sibling(void *arg)
{
	(void)arg;
	is_sibling = 1;
	atomic_store(&ready, 1);
	while (!atomic_load(&done))
		sched_yield();
	return NULL;
}

int main(void)
{
	pthread_t thread;
	assert(pthread_create(&thread, NULL, sibling, NULL) == 0);
	while (!atomic_load(&ready))
		sched_yield();

	struct sigaction sa = {.sa_handler = on_signal};
	sigemptyset(&sa.sa_mask);
	assert(sigaction(SIGUSR1, &sa, NULL) == 0);

	/* To the process, while the sibling runs. */
	assert(kill(getpid(), SIGUSR1) == 0);
	wait_handled(1);

	/* To the sibling itself. */
	int on_sibling = atomic_load(&handled_on_sibling);
	assert(pthread_kill(thread, SIGUSR1) == 0);
	wait_handled(2);
	assert(atomic_load(&handled_on_sibling) == on_sibling + 1);

	/* To the process, with the sibling the only thread that takes it. */
	sigset_t usr1;
	sigemptyset(&usr1);
	sigaddset(&usr1, SIGUSR1);
	assert(pthread_sigmask(SIG_BLOCK, &usr1, NULL) == 0);
	assert(kill(getpid(), SIGUSR1) == 0);
	wait_handled(3);
	assert(atomic_load(&handled_on_sibling) == on_sibling + 2);
	assert(pthread_sigmask(SIG_UNBLOCK, &usr1, NULL) == 0);

	atomic_store(&done, 1);
	assert(pthread_join(thread, NULL) == 0);

	puts("handled SIGUSR1 with a sibling thread running");
	return 0;
}
