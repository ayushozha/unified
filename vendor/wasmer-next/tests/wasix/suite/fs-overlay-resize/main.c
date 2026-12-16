// A host directory mapped at / is a read-only lower of the writable guest root.
// See <https://github.com/wasmerio/wasmer/pull/7192>.
//#MappedDirectory: .:/
//#PrefilledFile: path-shrink.txt:hello world
//#PrefilledFile: path-grow.txt:hello
//#PrefilledFile: fd-shrink.txt:hello world
//#PrefilledFile: fd-grow.txt:hello
//#ExpectedFile: path-shrink.txt:hello world
//#ExpectedFile: path-grow.txt:hello
//#ExpectedFile: fd-shrink.txt:hello world
//#ExpectedFile: fd-grow.txt:hello
//#ExpectedStdout: PASS

#include <assert.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

static void check_contents(int fd, const char *expected, size_t size)
{
	char buf[16];
	assert(read(fd, buf, sizeof buf) == (ssize_t)size);
	assert(memcmp(buf, expected, size) == 0);
}

static void check_path(const char *path, const char *expected, size_t size)
{
	int fd = open(path, O_RDONLY);
	assert(fd >= 0);
	check_contents(fd, expected, size);
	assert(close(fd) == 0);
}

static void resize_path(const char *path, const char *expected, size_t size)
{
	assert(truncate(path, size) == 0);
	check_path(path, expected, size);
}

static void resize_fd(const char *path, const char *expected, size_t size)
{
	int fd = open(path, O_RDWR);
	assert(fd >= 0);
	assert(ftruncate(fd, size) == 0);
	check_contents(fd, expected, size);
	assert(close(fd) == 0);
	check_path(path, expected, size);
}

int main(void)
{
	resize_path("/path-shrink.txt", "hello", 5);
	resize_path("/path-grow.txt", "hello\0\0\0", 8);
	resize_fd("/fd-shrink.txt", "hello", 5);
	resize_fd("/fd-grow.txt", "hello\0\0\0", 8);
	puts("PASS");
	return 0;
}
