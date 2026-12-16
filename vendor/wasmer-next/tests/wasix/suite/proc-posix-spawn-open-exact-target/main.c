// posix_spawn_file_actions_addopen places the file at exactly the requested
// child fd, closing an open target first.
// See <https://github.com/wasmerio/wasmer/pull/6991>.
//#AbstractConfig: mounted
//#MappedDirectory: .:/t
//#Config: occupied:mounted
//#Args: occupied
//#Config: empty:mounted
//#Args: empty
//#Config: ordered:mounted
//#Args: ordered
//#Config: at-fd-limit:mounted
//#Args: at-fd-limit
//#Config: huge:mounted
//#Args: huge
//#Config: stdio:mounted
//#Args: stdio
//#ExpectedStdout: parent stdout
//#Config: missing:mounted
//#Args: missing
//#Config: stdout-alias:mounted
//#Args: stdout-alias
//#ExpectedStdout: ST

#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <spawn.h>
#include <stdio.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/wait.h>
#include <unistd.h>

#define TARGET_FD 10
#define SPAWN_PIPE_READ_FD 14
#define PROGRAM "/t/main"
#define FIRST "/t/open-first"
#define LAST "/t/open-last"
#define DECOY "/t/open-decoy"
#define OUTPUT "/t/open-stdout"
#define MISSING "/t/open-missing"
#define HUGE_PATH "/t/open-huge"

extern char **environ;

static void seed(const char *path, char byte)
{
	int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0644);
	assert(fd >= 0);
	assert(write(fd, &byte, 1) == 1);
	assert(close(fd) == 0);
}

static char read_at(int fd)
{
	char byte;
	assert(pread(fd, &byte, 1, 0) == 1);
	return byte;
}

static void occupy_target(void)
{
	seed(DECOY, 'D');
	int fd = open(DECOY, O_RDONLY);
	assert(fd >= 0);
	assert(dup2(fd, TARGET_FD) == TARGET_FD);
	if (fd != TARGET_FD)
		assert(close(fd) == 0);
}

static void leave_room_for_spawn_pipe(void)
{
	struct rlimit limit;
	assert(getrlimit(RLIMIT_NOFILE, &limit) == 0);
	limit.rlim_cur = SPAWN_PIPE_READ_FD + 2;
	assert(setrlimit(RLIMIT_NOFILE, &limit) == 0);
	for (int fd; (fd = fcntl(TARGET_FD, F_DUPFD, 3)) >= 0;) {
		if (fd == SPAWN_PIPE_READ_FD) {
			assert(close(fd) == 0);
			return;
		}
	}
	assert(0 && "could not fill descriptors below the spawn pipe");
}

static int wait_status(pid_t pid)
{
	int status;
	assert(waitpid(pid, &status, 0) == pid);
	assert(WIFEXITED(status));
	return WEXITSTATUS(status);
}

static int out_of_range(void)
{
	struct rlimit limit;
	assert(getrlimit(RLIMIT_NOFILE, &limit) == 0);
	assert(limit.rlim_cur < INT_MAX);
	assert(unlink(HUGE_PATH) == 0 || errno == ENOENT);

	posix_spawn_file_actions_t actions;
	assert(posix_spawn_file_actions_init(&actions) == 0);
	// A libc that defers the range check must still fail before creating the file.
	int err = posix_spawn_file_actions_addopen(&actions, (int)limit.rlim_cur,
	                                           HUGE_PATH, O_WRONLY | O_CREAT, 0644);
	if (err == 0) {
		char *child_argv[] = {PROGRAM, "child", "read", "A", NULL};
		pid_t pid;
		err = posix_spawn(&pid, PROGRAM, &actions, NULL, child_argv, environ);
		if (err == 0)
			wait_status(pid);
	}
	assert(posix_spawn_file_actions_destroy(&actions) == 0);
	assert(err == EBADF);
	assert(access(HUGE_PATH, F_OK) == -1 && errno == ENOENT);
	return 0;
}

static int child(int argc, char **argv)
{
	assert(argc >= 3);
	if (strcmp(argv[2], "read") == 0) {
		assert(argc == 4);
		assert(read_at(TARGET_FD) == argv[3][0]);
	} else if (strcmp(argv[2], "stdio") == 0) {
		assert(write(STDOUT_FILENO, "child", 5) == 5);
	} else {
		assert(strcmp(argv[2], "stdout-alias") == 0);
		assert(write(TARGET_FD, "S", 1) == 1);
		assert(close(TARGET_FD) == 0);
		assert(write(STDOUT_FILENO, "T\n", 2) == 2);
	}
	return 0;
}

int main(int argc, char **argv)
{
	assert(argc >= 2);
	if (strcmp(argv[1], "child") == 0)
		return child(argc, argv);
	if (strcmp(argv[1], "huge") == 0)
		return out_of_range();

	const char *test = argv[1];
	posix_spawn_file_actions_t actions;
	assert(posix_spawn_file_actions_init(&actions) == 0);
	char *child_argv[] = {PROGRAM, "child", "read", "A", NULL};
	if (strcmp(test, "occupied") == 0 || strcmp(test, "empty") == 0 ||
	    strcmp(test, "ordered") == 0) {
		if (strcmp(test, "occupied") == 0)
			occupy_target();
		else
			assert(fcntl(TARGET_FD, F_GETFD) == -1 && errno == EBADF);
		seed(FIRST, 'A');
		assert(posix_spawn_file_actions_addopen(&actions, TARGET_FD, FIRST, O_RDONLY, 0) == 0);
		if (strcmp(test, "ordered") == 0) {
			seed(LAST, 'B');
			assert(posix_spawn_file_actions_addopen(&actions, TARGET_FD, LAST, O_RDONLY, 0) == 0);
			child_argv[3] = "B";
		}
	} else if (strcmp(test, "at-fd-limit") == 0) {
		occupy_target();
		seed(FIRST, 'A');
		leave_room_for_spawn_pipe();
		// The child releases the read end of libc's error pipe. Fill that slot
		// before replacing TARGET_FD so the replacement needs to close it first.
		assert(posix_spawn_file_actions_addopen(&actions, SPAWN_PIPE_READ_FD,
		                                       FIRST, O_RDONLY, 0) == 0);
		assert(posix_spawn_file_actions_addopen(&actions, TARGET_FD, FIRST, O_RDONLY, 0) == 0);
	} else if (strcmp(test, "stdio") == 0) {
		assert(posix_spawn_file_actions_addopen(&actions, STDOUT_FILENO, OUTPUT,
		                                       O_WRONLY | O_CREAT | O_TRUNC, 0644) == 0);
		child_argv[2] = "stdio";
	} else if (strcmp(test, "missing") == 0) {
		occupy_target();
		assert(unlink(MISSING) == -1 && errno == ENOENT);
		assert(posix_spawn_file_actions_addopen(&actions, TARGET_FD, MISSING, O_RDONLY, 0) == 0);
	} else {
		assert(strcmp(test, "stdout-alias") == 0);
		assert(posix_spawn_file_actions_addopen(&actions, TARGET_FD, "/dev/stdout", O_WRONLY, 0) == 0);
		child_argv[2] = "stdout-alias";
	}

	pid_t pid;
	int err = posix_spawn(&pid, PROGRAM, &actions, NULL, child_argv, environ);
	assert(posix_spawn_file_actions_destroy(&actions) == 0);
	if (strcmp(test, "missing") == 0) {
		assert(err == ENOENT || (err == 0 && wait_status(pid) == 127));
	} else {
		if (err)
			fprintf(stderr, "posix_spawn: %s (%d)\n", strerror(err), err);
		assert(err == 0);
		assert(wait_status(pid) == 0);
	}

	if (strcmp(test, "occupied") == 0 || strcmp(test, "missing") == 0 ||
	    strcmp(test, "at-fd-limit") == 0) {
		assert(read_at(TARGET_FD) == 'D');
		assert(close(TARGET_FD) == 0);
	} else if (strcmp(test, "empty") == 0 || strcmp(test, "ordered") == 0) {
		assert(fcntl(TARGET_FD, F_GETFD) == -1 && errno == EBADF);
	} else if (strcmp(test, "stdio") == 0) {
		int fd = open(OUTPUT, O_RDONLY);
		char output[6];
		assert(fd >= 0);
		assert(read(fd, output, sizeof(output)) == 5);
		assert(memcmp(output, "child", 5) == 0);
		assert(close(fd) == 0);
		assert(write(STDOUT_FILENO, "parent stdout\n", 14) == 14);
	}
	return 0;
}
