// Renaming over an existing name, alone and while other threads rename onto, look up, open
// and unlink the same name, on memfs and on a host mount: an open descriptor keeps the
// replaced file, renaming onto a hard link of the source does nothing, a dangling symlink
// moves as a link, a directory cannot be hard linked, a refused rename keeps its source, and
// racing calls only ever fail with ENOENT.
// See <https://github.com/wasmerio/wasmer/pull/7040>.
//#IgnoreMacOS: true
//#MappedDirectory: $temp:/host
//#ExpectedStdout: /tmp/rename-replace: ok
//#ExpectedStdout: /host/rename-replace: ok
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define CHECK(c) do { if (!(c)) { fprintf(stderr, "line %d: CHECK(%s) failed (errno %s)\n", __LINE__, #c, strerror(errno)); exit(1); } } while (0)
#define THREADS 6
#define ITERATIONS 300

static void write_file(const char *path, const char *contents)
{
	int fd = open(path, O_CREAT | O_TRUNC | O_WRONLY, 0644);
	CHECK(fd >= 0);
	size_t len = strlen(contents);
	CHECK(write(fd, contents, len) == (ssize_t)len);
	CHECK(close(fd) == 0);
}

static void read_fd(int fd, char *buf, size_t size)
{
	memset(buf, 0, size);
	CHECK(pread(fd, buf, size - 1, 0) >= 0);
}

// Later opens of a replaced name see the new file; an open descriptor keeps the old one.
static void replace_open_file(void)
{
	char buf[16];
	write_file("replace/target", "old");
	int old_fd = open("replace/target", O_RDONLY);
	CHECK(old_fd >= 0);
	read_fd(old_fd, buf, sizeof buf);
	CHECK(strcmp(buf, "old") == 0);

	write_file("replace/tmp", "new");
	CHECK(rename("replace/tmp", "replace/target") == 0);

	int new_fd = open("replace/target", O_RDONLY);
	CHECK(new_fd >= 0);
	read_fd(new_fd, buf, sizeof buf);
	CHECK(strcmp(buf, "new") == 0);
	read_fd(old_fd, buf, sizeof buf);
	CHECK(strcmp(buf, "old") == 0);

	errno = 0;
	CHECK(access("replace/tmp", F_OK) == -1 && errno == ENOENT);
	CHECK(close(old_fd) == 0);
	CHECK(close(new_fd) == 0);
}

// Renaming onto another link to the same file does nothing.
static void rename_onto_hard_link(void)
{
	write_file("link/a", "a");
	CHECK(link("link/a", "link/b") == 0);
	CHECK(rename("link/a", "link/b") == 0);
	CHECK(access("link/a", F_OK) == 0);
	CHECK(access("link/b", F_OK) == 0);
}

// Renaming a symlink moves the link itself, even if it dangles.
static void rename_dangling_symlink(void)
{
	char buf[32] = { 0 };
	CHECK(symlink("missing", "symlink/dangling") == 0);
	CHECK(rename("symlink/dangling", "symlink/moved") == 0);
	CHECK(readlink("symlink/moved", buf, sizeof buf - 1) == 7);
	CHECK(strcmp(buf, "missing") == 0);
}

// A directory cannot be hard linked, and the failed link leaves it in place.
static void link_directory(void)
{
	errno = 0;
	CHECK(link("linkdir", "linkdir/self") == -1);
	CHECK(errno == EPERM);
	CHECK(rename("linkdir", "linkdir-moved") == 0);
}

// A rename the filesystem itself refuses (a non-empty target directory) leaves the source
// name and its contents in place.
static void failed_rename_keeps_source(void)
{
	char buf[16];
	CHECK(mkdir("failed/src", 0755) == 0);
	CHECK(mkdir("failed/dst", 0755) == 0);
	write_file("failed/src/file", "src");
	write_file("failed/dst/file", "dst");
	errno = 0;
	CHECK(rename("failed/src", "failed/dst") == -1);
	CHECK(errno == ENOTEMPTY || errno == EEXIST);
	int fd = open("failed/src/file", O_RDONLY);
	CHECK(fd >= 0);
	read_fd(fd, buf, sizeof buf);
	CHECK(strcmp(buf, "src") == 0);
	CHECK(close(fd) == 0);
	CHECK(rename("failed/src", "failed/moved") == 0);
	CHECK(access("failed/moved/file", F_OK) == 0);
}

static char target[PATH_MAX];

static void *worker(void *arg)
{
	int id = (int)(intptr_t)arg;
	char tmp[PATH_MAX];
	char payload[32];
	snprintf(tmp, sizeof tmp, "%s-tmp-%d", target, id);
	snprintf(payload, sizeof payload, "payload-%d", id);

	for (int i = 0; i < ITERATIONS; i++) {
		write_file(tmp, payload);
		if (rename(tmp, target) != 0) {
			perror("rename");
			return (void *)1;
		}

		struct stat st;
		if (stat(target, &st) != 0 && errno != ENOENT) {
			perror("stat");
			return (void *)1;
		}

		int fd = open(target, O_RDONLY);
		if (fd >= 0) {
			char buf[32];
			read_fd(fd, buf, sizeof buf);
			close(fd);
			if (strncmp(buf, "payload-", 8) != 0) {
				fprintf(stderr, "read unexpected contents '%s'\n", buf);
				return (void *)1;
			}
		} else if (errno != ENOENT) {
			perror("open");
			return (void *)1;
		}

		if (i % 5 == 0 && unlink(target) != 0 && errno != ENOENT) {
			perror("unlink");
			return (void *)1;
		}
	}
	return NULL;
}

static void concurrent_replace(const char *base)
{
	snprintf(target, sizeof target, "%s/race/target", base);

	pthread_t threads[THREADS];
	for (int i = 0; i < THREADS; i++)
		CHECK(pthread_create(&threads[i], NULL, worker, (void *)(intptr_t)i) == 0);
	for (int i = 0; i < THREADS; i++) {
		void *result;
		CHECK(pthread_join(threads[i], &result) == 0);
		CHECK(result == NULL);
	}

	// Only the target can be left, and at most once.
	DIR *dir = opendir("race");
	CHECK(dir != NULL);
	int entries = 0;
	struct dirent *entry;
	while ((entry = readdir(dir)) != NULL) {
		if (!strcmp(entry->d_name, ".") || !strcmp(entry->d_name, ".."))
			continue;
		CHECK(strcmp(entry->d_name, "target") == 0);
		entries++;
	}
	CHECK(closedir(dir) == 0);
	CHECK(entries <= 1);
}

static void run(const char *base)
{
	CHECK(mkdir(base, 0755) == 0);
	CHECK(chdir(base) == 0);
	const char *dirs[] = { "replace", "link", "symlink", "linkdir", "failed", "race" };
	for (size_t i = 0; i < sizeof dirs / sizeof dirs[0]; i++)
		CHECK(mkdir(dirs[i], 0755) == 0);

	replace_open_file();
	rename_onto_hard_link();
	rename_dangling_symlink();
	link_directory();
	failed_rename_keeps_source();
	concurrent_replace(base);

	CHECK(chdir("/") == 0);
	printf("%s: ok\n", base);
	fflush(stdout);
}

int main(void)
{
	run("/tmp/rename-replace");
	run("/host/rename-replace");
	return 0;
}
