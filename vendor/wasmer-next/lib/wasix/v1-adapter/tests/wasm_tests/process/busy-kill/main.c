// A v1 guest that computes without making syscalls still dies of SIGKILL: a spinning child, and
// one whose threads all spin. The v2 suite's exec-busy-kill, for the v1 adapter, but for
// SIGTERM: v1's libc keeps the dispositions itself and has the host run its callback for every
// signal, so the host cannot tell a SIGTERM left at the default is fatal, and a busy guest takes
// it at its next syscall.
//#MappedDirectory: .:/t
//#ExpectedStdout: kill: signaled=1 sig=9
//#ExpectedStdout: threads: signaled=1 sig=9
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

static void *spin(void *arg)
{
	for (volatile unsigned long i = 0;; i++) {
	}
	return arg;
}

// The child tells it is spinning on the pipe whose write end it gets as its second argument.
static void child(char *mode, int ready)
{
	if (strcmp(mode, "threads") == 0) {
		for (int i = 0; i < 2; i++) {
			pthread_t thread;
			if (pthread_create(&thread, NULL, spin, NULL) != 0) {
				exit(2);
			}
		}
	}
	if (write(ready, "r", 1) != 1) {
		exit(3);
	}
	spin(NULL);
}

static void kill_spinning(char *mode, int sig)
{
	int ready[2];
	if (pipe(ready) != 0) {
		perror("pipe");
		exit(1);
	}
	char fd[16];
	snprintf(fd, sizeof fd, "%d", ready[1]);
	char *args[] = {"/t/main", mode, fd, NULL};
	pid_t pid;
	int status;
	if (posix_spawn(&pid, "/t/main", NULL, NULL, args, environ) != 0) {
		perror("posix_spawn");
		exit(1);
	}
	close(ready[1]);
	char byte;
	if (read(ready[0], &byte, 1) != 1) {
		perror("read");
		exit(1);
	}
	close(ready[0]);
	kill(pid, sig);
	if (waitpid(pid, &status, 0) != pid) {
		perror("waitpid");
		exit(1);
	}
	printf("%s: signaled=%d sig=%d\n", mode, WIFSIGNALED(status), WTERMSIG(status));
}

int main(int argc, char **argv)
{
	if (argc > 2) {
		child(argv[1], atoi(argv[2]));
	}
	kill_spinning("kill", SIGKILL);
	kill_spinning("threads", SIGKILL);
	return 0;
}
