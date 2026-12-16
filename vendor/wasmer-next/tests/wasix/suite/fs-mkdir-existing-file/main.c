// mkdir over a regular file fails with EEXIST and leaves the file and its
// single directory entry intact.
// See <https://github.com/wasmerio/wasmer/issues/7181>.
//#ExpectedStdout: PASS

#include <assert.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

int main(void) {
  const char dir[] = "/tmp/mkdir-existing-file";
  const char path[] = "/tmp/mkdir-existing-file/file";
  const char contents[] = "intact";
  assert(mkdir(dir, 0700) == 0);

  int fd = open(path, O_CREAT | O_EXCL | O_WRONLY, 0600);
  assert(fd >= 0);
  assert(write(fd, contents, sizeof contents) == sizeof contents);
  assert(close(fd) == 0);

  errno = 0;
  assert(mkdir(path, 0700) == -1);
  assert(errno == EEXIST);

  fd = open(path, O_RDONLY);
  assert(fd >= 0);
  struct stat st;
  assert(fstat(fd, &st) == 0 && S_ISREG(st.st_mode));
  char buf[sizeof contents];
  assert(read(fd, buf, sizeof buf) == sizeof buf);
  assert(memcmp(buf, contents, sizeof buf) == 0);
  assert(read(fd, buf, sizeof buf) == 0);
  assert(close(fd) == 0);

  DIR* stream = opendir(dir);
  assert(stream != NULL);
  unsigned matches = 0;
  for (;;) {
    errno = 0;
    struct dirent* entry = readdir(stream);
    if (entry == NULL) {
      assert(errno == 0);
      break;
    }
    if (strcmp(entry->d_name, "file") == 0) {
      matches++;
    }
  }
  assert(matches == 1);
  assert(closedir(stream) == 0);

  assert(unlink(path) == 0);
  assert(rmdir(dir) == 0);
  puts("PASS");
  return 0;
}
