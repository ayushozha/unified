#include <dlfcn.h>
#include <pthread.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

// The child spins in the side module on two threads, once it told so on the pipe whose write end
// it gets as its argument.
static void child(int ready)
{
	void *side = dlopen("./libside.so", RTLD_NOW);
	if (!side) {
		fprintf(stderr, "dlopen: %s\n", dlerror());
		exit(2);
	}
	void *(*spin)(void *) = (void *(*)(void *))dlsym(side, "side_spin");
	pthread_t thread;
	if (!spin || pthread_create(&thread, NULL, spin, NULL) != 0) {
		exit(3);
	}
	if (write(ready, "r", 1) != 1) {
		exit(4);
	}
	spin(NULL);
}

int main(int argc, char **argv)
{
	if (argc > 1) {
		child(atoi(argv[1]));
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
	char byte;
	if (read(ready[0], &byte, 1) != 1) {
		perror("read");
		return 1;
	}
	kill(pid, SIGKILL);
	if (waitpid(pid, &status, 0) != pid) {
		perror("waitpid");
		return 1;
	}
	printf("side: signaled=%d sig=%d\n", WIFSIGNALED(status), WTERMSIG(status));
	return 0;
}
