// Small writes, PIPE_BUF atomicity, and stdout redirection through an anonymous pipe.
// https://github.com/wasmerio/wasmer/pull/6299
// https://github.com/wasmerio/wasmer/issues/6148
//#ExpectedStdout: ok
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define CHECK(c)                                                                \
	do {                                                                    \
		if (!(c)) {                                                     \
			fprintf(stderr, "line %d: %s (errno=%d %s)\n",           \
			        __LINE__, #c, errno, strerror(errno));           \
			exit(1);                                                \
		}                                                               \
	} while (0)

static void check_nonblocking_writes(void)
{
	int fds[2];
	CHECK(pipe(fds) == 0);
	int flags = fcntl(fds[1], F_GETFL);
	CHECK(flags != -1);
	CHECK(fcntl(fds[1], F_SETFL, flags | O_NONBLOCK) == 0);

	// Fill with single-byte writes to reproduce issue #6148.
	for (int i = 0; i < 64 * 1024; ++i)
		CHECK(write(fds[1], "x", 1) == 1);
	CHECK(write(fds[1], "x", 1) == -1 && errno == EAGAIN);

	char data[PIPE_BUF];
	CHECK(read(fds[0], data, PIPE_BUF / 2) == PIPE_BUF / 2);
	memset(data, 'y', sizeof data);
	CHECK(write(fds[1], data, sizeof data) == -1 && errno == EAGAIN);
	CHECK(write(fds[1], "z", 1) == 1);

	// The retry has exactly enough room only if the rejected write added no bytes.
	CHECK(read(fds[0], data, PIPE_BUF / 2 + 1) == PIPE_BUF / 2 + 1);
	memset(data, 'y', sizeof data);
	CHECK(write(fds[1], data, sizeof data) == sizeof data);
	CHECK(close(fds[0]) == 0);
	CHECK(close(fds[1]) == 0);
}

static void check_redirected_stdout(void)
{
	int fds[2];
	CHECK(pipe2(fds, O_NONBLOCK) == 0);
	int saved = dup(STDOUT_FILENO);
	CHECK(saved != -1);
	CHECK(fflush(stdout) == 0);
	CHECK(dup2(fds[1], STDOUT_FILENO) == STDOUT_FILENO);
	CHECK(close(fds[1]) == 0);
	CHECK(fputs("piped", stdout) != EOF);
	CHECK(fflush(stdout) == 0);
	CHECK(dup2(saved, STDOUT_FILENO) == STDOUT_FILENO);
	CHECK(close(saved) == 0);

	char data[6];
	CHECK(read(fds[0], data, sizeof data) == 5);
	CHECK(memcmp(data, "piped", 5) == 0);
	CHECK(read(fds[0], data, sizeof data) == 0);
	CHECK(close(fds[0]) == 0);
}

int main(void)
{
	check_nonblocking_writes();
	check_redirected_stdout();
	puts("ok");
	return 0;
}
