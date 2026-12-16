#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

int main(void) {
  int fd = open("/tmp/file", O_CREAT | O_WRONLY, 0644);
  assert(fd >= 0);
  assert(close(fd) == 0);
  assert(mkdir("/tmp/empty", 0755) == 0);
  assert(mkdir("/tmp/src", 0755) == 0);
  assert(mkdir("/tmp/src/moved", 0755) == 0);
  assert(mkdir("/tmp/full", 0755) == 0);
  assert(mkdir("/tmp/full/keep", 0755) == 0);

  errno = 0;
  assert(rename("/tmp/file", "/tmp/empty") == -1);
  assert(errno == EISDIR);
  errno = 0;
  assert(rename("/tmp/src", "/tmp/full") == -1);
  assert(errno == ENOTEMPTY);

  struct stat st;
  assert(stat("/tmp/file", &st) == 0 && S_ISREG(st.st_mode));
  assert(stat("/tmp/full/keep", &st) == 0 && S_ISDIR(st.st_mode));
  assert(rename("/tmp/src", "/tmp/empty") == 0);
  assert(stat("/tmp/empty/moved", &st) == 0 && S_ISDIR(st.st_mode));
  errno = 0;
  assert(stat("/tmp/src", &st) == -1);
  assert(errno == ENOENT);
}
