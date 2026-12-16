// Hard links on a host-backed mount: link creates a real host link that shares the
// inode, unlink removes only the named path, and renaming a directory that holds one
// alias leaves the other alias in place.
// See <https://github.com/wasmerio/wasmer/pull/6939>.
//#UnixOnly: true
//#IgnoreMacOS: true
//#MappedDirectory: .:/links
//#CurrentDirectory: /links
//#ExpectedFile: original:hard link contents
//#ExpectedFile: after/alias:hard link contents
//#ExpectedStdout: unlink directory: EISDIR
//#ExpectedStdout: link: same inode, two links
//#ExpectedStdout: unlink: name removed, surviving link and open fd readable
//#ExpectedStdout: rename: both aliases readable at their expected paths

#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#define CHECK(condition)                                                      \
  do {                                                                        \
    if (!(condition)) {                                                       \
      fprintf(stderr, "line %d: %s failed (errno %d: %s)\n", __LINE__,         \
              #condition, errno, strerror(errno));                            \
      exit(1);                                                                \
    }                                                                         \
  } while (0)

static const char contents[] = "hard link contents";

static void check_contents(int fd) {
  char buffer[sizeof(contents)] = {0};
  CHECK(read(fd, buffer, sizeof(buffer)) == sizeof(contents) - 1);
  CHECK(memcmp(buffer, contents, sizeof(contents) - 1) == 0);
}

static void check_path(const char *path) {
  int fd = open(path, O_RDONLY);
  CHECK(fd >= 0);
  check_contents(fd);
  CHECK(close(fd) == 0);
}

int main(void) {
  struct stat original, alias;

  CHECK(mkdir("before", 0755) == 0);
  CHECK(unlink("before") == -1 && errno == EISDIR);
  puts("unlink directory: EISDIR");

  int fd = open("original", O_CREAT | O_EXCL | O_WRONLY, 0644);
  CHECK(fd >= 0);
  CHECK(write(fd, contents, sizeof(contents) - 1) == sizeof(contents) - 1);
  CHECK(close(fd) == 0);

  CHECK(link("original", "alias") == 0);
  CHECK(stat("original", &original) == 0);
  CHECK(stat("alias", &alias) == 0);
  CHECK(original.st_ino == alias.st_ino);
  CHECK(original.st_nlink == 2 && alias.st_nlink == 2);
  puts("link: same inode, two links");

  fd = open("alias", O_RDONLY);
  CHECK(fd >= 0);
  CHECK(unlink("alias") == 0);
  CHECK(stat("alias", &alias) == -1 && errno == ENOENT);
  CHECK(stat("original", &original) == 0 && original.st_nlink == 1);
  check_path("original");
  check_contents(fd);
  CHECK(close(fd) == 0);
  puts("unlink: name removed, surviving link and open fd readable");

  int dir = open(".", O_RDONLY | O_DIRECTORY);
  CHECK(dir >= 0);
  CHECK(linkat(dir, "original", dir, "before/alias", 0) == 0);
  CHECK(close(dir) == 0);
  check_path("before/alias");
  CHECK(rename("before", "after") == 0);
  CHECK(stat("before/alias", &alias) == -1 && errno == ENOENT);
  CHECK(stat("after/alias", &alias) == 0);
  CHECK(original.st_ino == alias.st_ino && alias.st_nlink == 2);
  check_path("original");
  check_path("after/alias");
  puts("rename: both aliases readable at their expected paths");
  return 0;
}
