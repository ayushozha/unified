// fsync and fdatasync on a read-only directory descriptor succeed after entries change
// in it, on memfs and on a host mount.
// See <https://github.com/wasmerio/wasmer/pull/7047>.
//#MappedDirectory: $temp:/host
//#ExpectedStdout: PASS

#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static int sync_directory(const char *path)
{
	assert(mkdir(path, 0700) == 0);
	int dir = open(path, O_RDONLY | O_DIRECTORY);
	assert(dir >= 0);

	int file = openat(dir, "new", O_CREAT | O_EXCL | O_WRONLY, 0600);
	assert(file >= 0);
	assert(close(file) == 0);
	assert(renameat(dir, "new", dir, "renamed") == 0);

	int failed = 0;
	if (fsync(dir) != 0) {
		int error = errno;
		fprintf(stderr, "fsync(%s): %s (errno %d)\n", path, strerror(error), error);
		failed = 1;
	}
	if (fdatasync(dir) != 0) {
		int error = errno;
		fprintf(stderr, "fdatasync(%s): %s (errno %d)\n", path, strerror(error), error);
		failed = 1;
	}
	assert(unlinkat(dir, "renamed", 0) == 0);
	assert(close(dir) == 0);
	assert(rmdir(path) == 0);
	return failed;
}

int main(void)
{
	int failed = sync_directory("/fsync-directory");
	failed |= sync_directory("/host/fsync-directory");
	if (failed)
		return 1;
	puts("PASS");
	return 0;
}
