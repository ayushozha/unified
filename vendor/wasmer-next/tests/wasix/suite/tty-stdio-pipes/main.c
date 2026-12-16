// Piped stdio is no terminal: isatty fails with ENOTTY and fstat reports a FIFO,
// on descriptors 0-2 and their duplicates.
// Originally reported: https://github.com/wasmerio/wasmer/pull/6974
//#ExpectedStdout: ok
#include <assert.h>
#include <errno.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

static int check(int fd)
{
	errno = 0;
	int tty = isatty(fd);
	int tty_errno = errno;
	struct stat st;
	assert(fstat(fd, &st) == 0);
	if (tty == 0 && tty_errno == ENOTTY && S_ISFIFO(st.st_mode))
		return 0;

	fprintf(stderr, "fd %d: expected FIFO, isatty=%d (errno=%d), type=%o\n",
		fd, tty, tty_errno, st.st_mode & S_IFMT);
	return 1;
}

int main(void)
{
	int failed = 0;
	for (int fd = STDIN_FILENO; fd <= STDERR_FILENO; fd++) {
		failed |= check(fd);

		int copy = dup(fd);
		assert(copy > STDERR_FILENO);
		failed |= check(copy);
		assert(close(copy) == 0);
	}
	if (!failed)
		puts("ok");
	return failed;
}
