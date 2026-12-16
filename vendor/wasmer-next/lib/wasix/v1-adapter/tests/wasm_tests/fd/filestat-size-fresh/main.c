// File sizes follow writes, truncation, and rename replacement.
// See <https://github.com/wasmerio/wasmer/pull/6940>.
//#MappedDirectory: $temp:/host-filestat
//#ExpectedStdout: PASS
#include <assert.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

static int failures;

static off_t fd_size(int fd) {
  struct stat st;
  assert(fstat(fd, &st) == 0);
  return st.st_size;
}

static off_t path_size(const char* path) {
  struct stat st;
  assert(stat(path, &st) == 0);
  return st.st_size;
}

static void check_size(const char* path, const char* step, off_t actual,
                       off_t expected) {
  if (actual != expected) {
    fprintf(stderr, "%s %s: got size %lld, expected %lld\n", path, step,
            (long long)actual, (long long)expected);
    failures++;
  }
}

static off_t check_sizes(const char* path, int fd, const char* step,
                         off_t expected) {
  off_t size = fd_size(fd);
  check_size(path, step, size, expected);
  check_size(path, "stat", path_size(path), expected);
  return size;
}

static void test_resize(const char* path) {
  int fd = open(path, O_CREAT | O_EXCL | O_RDWR, 0600);
  assert(fd >= 0);
  check_sizes(path, fd, "before write", 0);

  assert(write(fd, "1234", 4) == 4);
  check_sizes(path, fd, "after write", 4);

  int second = open(path, O_RDWR);
  assert(second >= 0);
  assert(lseek(second, 9, SEEK_SET) == 9);
  assert(write(second, "!", 1) == 1);
  check_sizes(path, fd, "after second fd extends", 10);
  check_sizes(path, second, "writing fd", 10);

  assert(ftruncate(second, 2) == 0);
  check_sizes(path, fd, "after second fd truncates", 2);
  check_sizes(path, second, "truncating fd", 2);
  assert(close(second) == 0);
  assert(close(fd) == 0);
  assert(unlink(path) == 0);
}

static int create_file(const char* path, const char* contents) {
  int fd = open(path, O_CREAT | O_EXCL | O_RDWR, 0600);
  assert(fd >= 0);
  size_t size = strlen(contents);
  assert(write(fd, contents, size) == (ssize_t)size);
  check_sizes(path, fd, "before rename", (off_t)size);
  assert(lseek(fd, 0, SEEK_SET) == 0);
  return fd;
}

static void check_contents(const char* path, int fd, off_t size,
                           const char* expected) {
  char buf[64];
  assert(size >= 0 && size <= (off_t)sizeof(buf));
  size_t total = 0;
  while (total < (size_t)size) {
    ssize_t n = read(fd, buf + total, (size_t)size - total);
    assert(n >= 0);
    if (n == 0) {
      fprintf(stderr, "%s: EOF after %zu of %lld reported bytes\n", path, total,
              (long long)size);
      failures++;
      return;
    }
    total += (size_t)n;
  }
  assert(total == strlen(expected) && memcmp(buf, expected, total) == 0);
  assert(read(fd, buf, 1) == 0);
}

static void test_replace(const char* source, const char* target,
                         const char* replacement, const char* original,
                         int keep_target_open) {
  int old = create_file(target, original);
  if (!keep_target_open) assert(close(old) == 0);
  assert(close(create_file(source, replacement)) == 0);

  assert(rename(source, target) == 0);
  off_t expected_size = (off_t)strlen(replacement);
  check_size(target, "stat before reopening", path_size(target), expected_size);
  int fd = open(target, O_RDONLY);
  assert(fd >= 0);
  off_t size = check_sizes(target, fd, "after replacement", expected_size);
  check_contents(target, fd, size, replacement);

  if (keep_target_open) {
    /* The old descriptor still refers to the replaced file. */
    off_t old_size = fd_size(old);
    check_size(target, "old fd after replacement", old_size,
               (off_t)strlen(original));
    check_contents(target, old, old_size, original);
    assert(close(old) == 0);
  }

  assert(close(fd) == 0);
  assert(unlink(target) == 0);
}

static void test_filesystem(const char* dir) {
  char a[64], b[64];
  snprintf(a, sizeof(a), "%s/filestat-a", dir);
  snprintf(b, sizeof(b), "%s/filestat-b", dir);

  const char* large = "abcdefghijklmnopqrstuvwxyz";
  const char* small = "XYZ";
  test_resize(a);
  test_replace(b, a, small, large, 0);
  test_replace(b, a, small, large, 1);
  test_replace(a, b, large, small, 0);
  test_replace(a, b, large, small, 1);
}

int main(void) {
  test_filesystem("/tmp");
  test_filesystem("/host-filestat");
  if (failures) return 1;
  puts("PASS");
  return 0;
}
