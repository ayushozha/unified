// Piped host stdin is a FIFO, not a terminal.
// Originally reported: https://github.com/wasmerio/wasmer/pull/6699
//#Stdin: x
//#ExpectedStdout: ok
#include <assert.h>
#include <errno.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

int main(void)
{
	struct stat st;
	assert(fstat(STDIN_FILENO, &st) == 0);
	assert(S_ISFIFO(st.st_mode));
	assert(isatty(STDIN_FILENO) == 0 && errno == ENOTTY);

	char byte;
	assert(read(STDIN_FILENO, &byte, 1) == 1 && byte == 'x');
	puts("ok");
	return 0;
}
