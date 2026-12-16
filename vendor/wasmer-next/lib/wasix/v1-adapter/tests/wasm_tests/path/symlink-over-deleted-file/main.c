// O_CREAT | O_EXCL | O_TRUNC leaves an existing file intact; a deleted file's
// name reused for a symlink reads through the link, and unlinking the link
// does not bring the deleted file back. On memfs and a host mount, or on a
// directory given as the argument (a writable package volume whose lower
// layer holds "notes").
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

static void run(const char* dir, int prefilled) {
  assert(chdir(dir) == 0);
  if (!prefilled) {
    int fd = open("notes", O_CREAT | O_EXCL | O_WRONLY, 0600);
    assert(fd >= 0);
    assert(write(fd, "original", 8) == 8);
    assert(close(fd) == 0);
  }

  struct stat st;
  char byte;
  assert(open("notes", O_CREAT | O_EXCL | O_WRONLY | O_TRUNC, 0600) == -1);
  assert(errno == EEXIST);
  int fd = open("notes", O_RDONLY);
  assert(fd >= 0);
  char original[8];
  assert(read(fd, original, sizeof(original)) == sizeof(original));
  assert(memcmp(original, "original", sizeof(original)) == 0);
  assert(close(fd) == 0);
  fd = open("target", O_CREAT | O_EXCL | O_WRONLY, 0600);
  assert(fd >= 0);
  assert(write(fd, "X", 1) == 1);
  assert(close(fd) == 0);

  assert(unlink("notes") == 0);
  assert(lstat("notes", &st) == -1 && errno == ENOENT);
  assert(symlink("target", "notes") == 0);
  assert(lstat("notes", &st) == 0 && S_ISLNK(st.st_mode));
  fd = open("notes", O_RDONLY);
  assert(fd >= 0);
  assert(read(fd, &byte, 1) == 1 && byte == 'X');
  assert(close(fd) == 0);
  assert(unlink("notes") == 0);
  assert(lstat("notes", &st) == -1 && errno == ENOENT);
}

int main(int argc, char** argv) {
  if (argc == 2) {
    // A writable package volume with a lower file named "notes".
    run(argv[1], 1);
  } else {
    run("/tmp", 0);
    run("/host", 0);
  }
  puts("ok");
  return 0;
}
