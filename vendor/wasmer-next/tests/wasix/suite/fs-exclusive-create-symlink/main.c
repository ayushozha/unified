// open(O_CREAT | O_EXCL) fails with EEXIST on any existing final entry, a
// regular file (without truncating it) or a dangling symlink, with or without
// O_NOFOLLOW, and never creates the link target; on memfs and a host mount.
// See <https://github.com/wasmerio/wasmer/pull/7205>.
//#MappedDirectory: $temp:/host
//#ExpectedStdout: ok

#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static void run(const char* dir) {
  assert(chdir(dir) == 0);
  struct stat st;

  const char contents[] = "winner";
  int fd = open("occupied", O_CREAT | O_EXCL | O_WRONLY, 0600);
  assert(fd >= 0);
  assert(write(fd, contents, sizeof(contents)) == sizeof(contents));
  assert(close(fd) == 0);
  assert(open("occupied", O_CREAT | O_EXCL | O_WRONLY | O_TRUNC, 0600) == -1);
  assert(errno == EEXIST);
  fd = open("occupied", O_RDONLY);
  assert(fd >= 0);
  char actual[sizeof(contents)];
  assert(read(fd, actual, sizeof(actual)) == sizeof(actual));
  assert(memcmp(actual, contents, sizeof(contents)) == 0);
  assert(close(fd) == 0);

  assert(symlink("target", "link") == 0);

  // The link already exists, so exclusive creation fails with or without
  // O_NOFOLLOW.
  assert(open("link", O_CREAT | O_EXCL | O_WRONLY | O_NOFOLLOW, 0600) == -1);
  assert(errno == EEXIST);
  assert(open("link", O_CREAT | O_EXCL | O_WRONLY, 0600) == -1);
  assert(errno == EEXIST);
  assert(lstat("target", &st) == -1);
  assert(errno == ENOENT);

  // With O_EXCL cleared, O_NOFOLLOW determines whether open creates the target.
  assert(open("link", O_CREAT | O_WRONLY | O_NOFOLLOW, 0600) == -1);
  assert(errno == ELOOP);
  fd = open("link", O_CREAT | O_WRONLY, 0600);
  assert(fd >= 0);
  assert(close(fd) == 0);
  assert(lstat("target", &st) == 0);
  assert(S_ISREG(st.st_mode));
  assert(mkdir("dir", 0700) == 0);
  assert(symlink("dir", "alias") == 0);
  fd = open("alias/new", O_CREAT | O_EXCL | O_WRONLY | O_NOFOLLOW, 0600);
  assert(fd >= 0);
  assert(close(fd) == 0);
  assert(lstat("dir/new", &st) == 0);
  assert(S_ISREG(st.st_mode));
}

int main(int argc, char** argv) {
  if (argc == 2) {
    run(argv[1]);
  } else {
    run("/tmp");
    run("/host");
  }
  puts("ok");
  return 0;
}
