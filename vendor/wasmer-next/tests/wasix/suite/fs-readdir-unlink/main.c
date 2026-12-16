// Unlinking entries as readdir returns them leaves no entry unvisited, on memfs and on a
// host mount.
// See <https://github.com/wasmerio/wasmer/pull/6941>.
//#MappedDirectory: $temp:/host
//#ExpectedStdout: PASS
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define CHECK(c) do { if (!(c)) { fprintf(stderr, "line %d: CHECK(%s) failed (errno %s)\n", __LINE__, #c, strerror(errno)); exit(1); } } while (0)
#define FILE_COUNT 256

static void remove_while_reading(const char *dir)
{
	char path[512];
	CHECK(mkdir(dir, 0700) == 0);
	// Each name is 180 bytes, so libc's 2048-byte getdents buffer refills repeatedly.
	for (int i = 0; i < FILE_COUNT; i++) {
		snprintf(path, sizeof path, "%s/entry-%03d-%0170d", dir, i, 0);
		int fd = open(path, O_WRONLY | O_CREAT | O_EXCL, 0600);
		CHECK(fd >= 0);
		CHECK(close(fd) == 0);
	}

	DIR *stream = opendir(dir);
	CHECK(stream != NULL);
	int removed = 0;
	for (;;) {
		errno = 0;
		struct dirent *entry = readdir(stream);
		if (!entry) {
			CHECK(errno == 0);
			break;
		}
		if (!strcmp(entry->d_name, ".") || !strcmp(entry->d_name, ".."))
			continue;
		snprintf(path, sizeof path, "%s/%s", dir, entry->d_name);
		CHECK(unlink(path) == 0);
		removed++;
	}
	CHECK(closedir(stream) == 0);
	int result = rmdir(dir);
	if (result != 0 || removed != FILE_COUNT)
		fprintf(stderr, "%s: removed %d/%d files, rmdir: %s\n", dir, removed,
			FILE_COUNT, result == 0 ? "success" : strerror(errno));
	CHECK(result == 0 && removed == FILE_COUNT);
}

int main(void)
{
	remove_while_reading("/tmp/readdir-unlink");
	remove_while_reading("/host/readdir-unlink");
	puts("PASS");
	return 0;
}
