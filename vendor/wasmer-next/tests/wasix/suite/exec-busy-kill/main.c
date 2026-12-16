// A guest that computes without making syscalls still dies of a fatal signal: SIGKILL and a
// SIGTERM it leaves at the default end a spinning child, and SIGKILL one whose threads all spin,
// one that spins after a handler's siglongjmp, and one that spins after its vfork child exited.
// The engine interrupts the guest's code; the kill is not resumable, so a handler on a busy guest
// still waits for its next syscall (exec-busy-signals).
//#MappedDirectory: .:/t
//#ExpectedStdout: kill: signaled=1 sig=9
//#ExpectedStdout: term: signaled=1 sig=15
//#ExpectedStdout: threads: signaled=1 sig=9
//#ExpectedStdout: jmp: signaled=1 sig=9
//#ExpectedStdout: vfork: signaled=1 sig=9
#include <pthread.h>
#include <setjmp.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

static sigjmp_buf jump;

static void jump_back(int sig)
{
	siglongjmp(jump, sig);
}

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
	// The guest goes on from an import that threw into it, with no syscall after: the
	// handler's siglongjmp, the vfork return.
	if (strcmp(mode, "jmp") == 0) {
		signal(SIGUSR1, jump_back);
		if (sigsetjmp(jump, 1) == 0) {
			raise(SIGUSR1);
			exit(4);
		}
	}
	if (strcmp(mode, "vfork") == 0 && vfork() == 0) {
		_exit(0);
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
	// The child is past its write, in its spin.
	struct timespec spinning = {0, 50 * 1000 * 1000};
	nanosleep(&spinning, NULL);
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
	kill_spinning("term", SIGTERM);
	kill_spinning("threads", SIGKILL);
	kill_spinning("jmp", SIGKILL);
	kill_spinning("vfork", SIGKILL);
	return 0;
}
