// Unlinking entries as readdir and fd_readdir return them leaves no entry
// unvisited, on memfs and on a host mount.
// See <https://github.com/wasmerio/wasmer/pull/6941>.
//#MappedDirectory: $temp:/host
//#ExpectedStdout: PASS

#include <assert.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include <wasi/api.h>

#define FILE_COUNT 256

static void populate(const char* dir) {
  assert(mkdir(dir, 0700) == 0);
  // Enough long names for several directory reads.
  for (int i = 0; i < FILE_COUNT; i++) {
    char path[512];
    snprintf(path, sizeof path, "%s/entry-%03d-%0170d", dir, i, 0);
    int fd = open(path, O_WRONLY | O_CREAT | O_EXCL, 0600);
    assert(fd >= 0);
    assert(close(fd) == 0);
  }
}

static int remove_entry(const char* dir, const char* name) {
  if (!strcmp(name, ".") || !strcmp(name, "..")) {
    return 0;
  }
  char path[512];
  snprintf(path, sizeof path, "%s/%s", dir, name);
  assert(unlink(path) == 0);
  return 1;
}

static void check_empty(const char* dir, const char* variant, int removed) {
  int result = rmdir(dir);
  if (result != 0 || removed != FILE_COUNT) {
    fprintf(stderr, "%s on %s removed %d/%d files, rmdir: %s\n", variant,
            dir, removed, FILE_COUNT, result == 0 ? "success" : strerror(errno));
  }
  assert(result == 0 && removed == FILE_COUNT);
}

static void test_readdir(const char* dir) {
  populate(dir);
  DIR* stream = opendir(dir);
  assert(stream != NULL);
  int removed = 0;
  for (;;) {
    errno = 0;
    struct dirent* entry = readdir(stream);
    if (entry == NULL) {
      assert(errno == 0);
      break;
    }
    removed += remove_entry(dir, entry->d_name);
  }
  assert(closedir(stream) == 0);
  check_empty(dir, "readdir", removed);
}

static void test_fd_readdir(const char* dir) {
  populate(dir);
  int fd = open(dir, O_RDONLY | O_DIRECTORY);
  assert(fd >= 0);
  __wasi_dircookie_t cookie = 0;
  int removed = 0;
  for (;;) {
    char buf[512];
    size_t used;
    assert(__wasi_fd_readdir(fd, (unsigned char*)buf, sizeof buf, cookie,
                             &used) == 0);
    assert(used <= sizeof buf);
    if (used == 0) {
      break;
    }
    __wasi_dircookie_t previous = cookie;
    for (size_t pos = 0; used - pos >= sizeof(__wasi_dirent_t);) {
      __wasi_dirent_t entry;
      memcpy(&entry, buf + pos, sizeof entry);
      pos += sizeof entry;
      // Retry a truncated record next time using the last complete cookie.
      if (entry.d_namlen > used - pos) {
        break;
      }
      char name[256];
      assert(entry.d_namlen < sizeof name);
      memcpy(name, buf + pos, entry.d_namlen);
      name[entry.d_namlen] = '\0';
      removed += remove_entry(dir, name);
      pos += entry.d_namlen;
      cookie = entry.d_next;
    }
    assert(cookie != previous);
  }
  assert(close(fd) == 0);
  check_empty(dir, "fd_readdir", removed);
}

int main(void) {
  test_readdir("/tmp/readdir-unlink");
  test_readdir("/host/readdir-unlink");
  test_fd_readdir("/tmp/readdir-unlink");
  test_fd_readdir("/host/readdir-unlink");
  puts("PASS");
  return 0;
}
