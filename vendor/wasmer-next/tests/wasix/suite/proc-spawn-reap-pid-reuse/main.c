// Leave one PID available after wrap so even one leaked PID breaks the spawn loop.
// See <https://github.com/wasmerio/wasmer/issues/6787>.
//#MappedDirectory: .:/t
//#User: 0:0
//#ExpectedStdout: reaped 64 children using the same PID
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/wait.h>
#include <unistd.h>

extern char **environ;

static void set_pid_sysctl(const char *path, const char *value)
{
	int fd = open(path, O_WRONLY);
	if (fd < 0 || write(fd, value, 3) != 3 || close(fd) != 0) {
		perror(path);
		exit(1);
	}
}

int main(int argc, char **argv)
{
	if (argc > 1)
		return 7;

	set_pid_sysctl("/proc/sys/kernel/pid_max", "301");
	set_pid_sysctl("/proc/sys/kernel/ns_last_pid", "299");

	for (int i = 0; i < 64; i++) {
		char *args[] = {argv[0], "child", NULL};
		pid_t pid;
		int err = posix_spawn(&pid, "/t/main", NULL, NULL, args, environ);
		if (err) {
			errno = err;
			perror("posix_spawn");
			return 2;
		}
		int status;
		if (pid != 300 || waitpid(pid, &status, 0) != pid ||
		    !WIFEXITED(status) || WEXITSTATUS(status) != 7)
			return 3;
		if (kill(pid, 0) != -1 || errno != ESRCH)
			return 4;
	}
	puts("reaped 64 children using the same PID");
	return 0;
}
