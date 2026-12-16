// SIGKILL to a vfork child that computes on its parent's stack kills the child alone: the parent
// resumes from vfork and reaps it, as on Linux. The engine's interrupt would end the parent's
// stack too, so the child is not interrupted; it dies at its next syscall.
//#ExpectedStdout: child: signaled=1 sig=9
//#ExpectedStdout: parent: resumed
#include <pthread.h>
#include <signal.h>
#include <stdio.h>
#include <sys/wait.h>
#include <unistd.h>

static volatile pid_t child_pid;
static volatile int sent;

// Kills the child once it computes, then lets it go on to a syscall.
static void *killer(void *arg)
{
	while (child_pid == 0) {
		usleep(1000);
	}
	usleep(50 * 1000);
	kill(child_pid, SIGKILL);
	sent = 1;
	return arg;
}

int main(void)
{
	pthread_t thread;
	if (pthread_create(&thread, NULL, killer, NULL) != 0) {
		perror("pthread_create");
		return 1;
	}
	pid_t pid = vfork();
	if (pid == 0) {
		child_pid = getpid();
		while (!sent) {
		}
		getppid();
		_exit(7);
	}
	if (pid < 0) {
		perror("vfork");
		return 1;
	}
	int status;
	if (waitpid(pid, &status, 0) != pid) {
		perror("waitpid");
		return 1;
	}
	pthread_join(thread, NULL);
	printf("child: signaled=%d sig=%d\n", WIFSIGNALED(status), WTERMSIG(status));
	printf("parent: resumed\n");
	return 0;
}
