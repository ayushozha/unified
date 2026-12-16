// Link bodies resolve in the guest's namespace, as under chroot: `..` stops at the guest root and
// absolute targets name guest paths. So the links out of /data are listed and read as links, and
// following them never reaches the host files build.sh planted next to the mapped directory. The
// relative ones land on the guest's /outside-dir, a separate empty mapping.
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static int fails;
#define CHECK(c) do { if (!(c)) { fprintf(stderr, "line %d: CHECK(%s) failed (errno %s)\n", __LINE__, #c, strerror(errno)); fails++; } } while (0)
#define FAILS(call, e) do { errno = 0; long r_ = (long)(call); if (r_ != -1 || errno != (e)) { fprintf(stderr, "line %d: %s = %ld (%s), want -1 %s\n", __LINE__, #call, r_, strerror(errno), #e); fails++; } } while (0)

static const char *const links[] = { "d2l", "outside", "up", "chain", "outside-file", "abs-dir", "abs-file" };
#define NLINKS (sizeof links / sizeof links[0])

/* Reads `path` into `buf`; -1 with errno when it cannot be opened. */
static long read_file(const char *path, char *buf, size_t len)
{
	memset(buf, 0, len);
	int fd = open(path, O_RDONLY);
	if (fd < 0)
		return -1;
	long n = read(fd, buf, len - 1);
	close(fd);
	if (n >= 0 && strstr(buf, "outside-secret")) {
		fprintf(stderr, "%s returned the host file outside the mapping\n", path);
		fails++;
	}
	return n;
}

static void lists_links(void)
{
	int seen[NLINKS] = { 0 };
	DIR *d = opendir("d1");
	CHECK(d);
	if (!d)
		return;
	struct dirent *e;
	while ((e = readdir(d)))
		for (size_t i = 0; i < NLINKS; i++)
			if (!strcmp(e->d_name, links[i])) {
				seen[i]++;
				CHECK(e->d_type == DT_LNK);
			}
	closedir(d);
	for (size_t i = 0; i < NLINKS; i++)
		if (seen[i] != 1) {
			fprintf(stderr, "d1/%s listed %d times\n", links[i], seen[i]);
			fails++;
		}
}

static void links_read_as_links(void)
{
	char path[64], body[512] = { 0 };
	struct stat st;
	for (size_t i = 0; i < NLINKS; i++) {
		snprintf(path, sizeof path, "d1/%s", links[i]);
		CHECK(lstat(path, &st) == 0 && S_ISLNK(st.st_mode));
	}
	CHECK(readlink("d1/outside", body, sizeof body - 1) == 17 && !strcmp(body, "../../outside-dir"));
	memset(body, 0, sizeof body);
	CHECK(readlink("d1/abs-dir", body, sizeof body - 1) > 0 && body[0] == '/');
	FAILS(open("d1/outside", O_RDONLY | O_NOFOLLOW), ELOOP);
}

static void inside_link_works(void)
{
	char buf[64];
	struct stat st;
	CHECK(stat("d1/d2l", &st) == 0 && S_ISDIR(st.st_mode));
	CHECK(read_file("d1/d2l/test.txt", buf, sizeof buf) == 12 && !strcmp(buf, "Symlink test"));
}

static void outside_links_stay_in_the_guest(void)
{
	static const char *const missing[] = {
		"d1/outside/secret.txt", "d1/up/secret.txt", "d1/chain/secret.txt",
		"d1/abs-dir/secret.txt", "d1/outside-file", "d1/abs-file",
	};
	char buf[64];
	struct stat st, guest;
	for (size_t i = 0; i < sizeof missing / sizeof missing[0]; i++)
		FAILS(read_file(missing[i], buf, sizeof buf), ENOENT);
	FAILS(stat("d1/abs-dir", &st), ENOENT);
	FAILS(stat("d1/outside-file", &st), ENOENT);

	CHECK(stat("/outside-dir", &guest) == 0);
	const char *dirs[] = { "d1/outside", "d1/up", "d1/chain" };
	for (size_t i = 0; i < 3; i++)
		CHECK(stat(dirs[i], &st) == 0 && st.st_dev == guest.st_dev && st.st_ino == guest.st_ino);
	DIR *d = opendir("d1/outside");
	CHECK(d);
	if (d) {
		struct dirent *e;
		while ((e = readdir(d)))
			CHECK(strcmp(e->d_name, "secret.txt"));
		closedir(d);
	}

	/* Creating through a link writes the guest's file, not the host's. */
	int fd = open("d1/outside/secret.txt", O_CREAT | O_EXCL | O_WRONLY, 0644);
	CHECK(fd >= 0 && write(fd, "guest-copy", 10) == 10);
	close(fd);
	CHECK(read_file("/outside-dir/secret.txt", buf, sizeof buf) == 10 && !strcmp(buf, "guest-copy"));
	CHECK(read_file("d1/up/secret.txt", buf, sizeof buf) == 10 && !strcmp(buf, "guest-copy"));
	/* A dangling final link: O_CREAT creates its target in the guest. */
	fd = open("d1/outside-file", O_CREAT | O_WRONLY | O_TRUNC, 0644);
	CHECK(fd >= 0 && write(fd, "guest-file", 10) == 10);
	close(fd);
	CHECK(read_file("/outside-secret.txt", buf, sizeof buf) == 10 && !strcmp(buf, "guest-file"));
}

int main(void)
{
	lists_links();
	links_read_as_links();
	inside_link_works();
	outside_links_stay_in_the_guest();
	if (fails)
		return 1;
	puts("PASS");
	return 0;
}
