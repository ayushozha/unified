#include <dlfcn.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

static int ready_fd;
static void *(*spin)(void *);

// Tells the parent on the pipe that it goes on to spin in the side module.
static void *spin_ready(void *arg)
{
	if (write(ready_fd, "r", 1) != 1) {
		exit(4);
	}
	return spin(arg);
}

// The child spins in the side module on two threads, once each told so on the pipe whose write
// end it gets as its argument.
static void child(void)
{
	void *side = dlopen("/t/libside.so", RTLD_NOW);
	if (!side) {
		fprintf(stderr, "dlopen: %s\n", dlerror());
		exit(2);
	}
	spin = (void *(*)(void *))dlsym(side, "side_spin");
	pthread_t thread;
	if (!spin || pthread_create(&thread, NULL, spin_ready, NULL) != 0) {
		exit(3);
	}
	spin_ready(NULL);
}

int main(int argc, char **argv, char **envp)
{
	(void)envp;
	if (argc > 1) {
		ready_fd = atoi(argv[1]);
		child();
	}
	int ready[2];
	if (pipe(ready) != 0) {
		perror("pipe");
		return 1;
	}
	char fd[16];
	snprintf(fd, sizeof fd, "%d", ready[1]);
	char *args[] = {"/t/main", fd, NULL};
	pid_t pid;
	int status;
	if (posix_spawn(&pid, "/t/main", NULL, NULL, args, environ) != 0) {
		perror("posix_spawn");
		return 1;
	}
	close(ready[1]);
	for (int i = 0; i < 2; i++) {
		char byte;
		if (read(ready[0], &byte, 1) != 1) {
			perror("read");
			return 1;
		}
	}
	// Both threads are past their write, in the side module.
	struct timespec spinning = {0, 50 * 1000 * 1000};
	nanosleep(&spinning, NULL);
	kill(pid, SIGKILL);
	if (waitpid(pid, &status, 0) != pid) {
		perror("waitpid");
		return 1;
	}
	printf("side: signaled=%d sig=%d\n", WIFSIGNALED(status), WTERMSIG(status));
	return 0;
}
