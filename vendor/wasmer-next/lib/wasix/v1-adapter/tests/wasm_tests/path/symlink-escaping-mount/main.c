#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

// Host symlinks in a mounted directory whose targets lie outside it. The guest
// resolves link bodies in its own namespace, as Linux does under chroot: `..`
// stops at the guest root and absolute targets name guest paths. The links are
// listed and read as links, and following them never reaches the host files
// that `build.sh` planted next to the mount. The relative links land on the
// guest's /outside-dir, a separate empty mount.
// See <https://github.com/wasmerio/wasmer/pull/6731>.

static int fails;

#define CHECK(c)                                                        \
  do {                                                                  \
    if (!(c)) {                                                         \
      fprintf(stderr, "line %d: CHECK(%s) failed (errno %s)\n",         \
              __LINE__, #c, strerror(errno));                           \
      fails++;                                                          \
    }                                                                   \
  } while (0)

static const char* const links[] = {
    "d2l", "outside", "up", "chain", "outside-file", "abs-dir", "abs-file",
};
#define NLINKS (sizeof(links) / sizeof(links[0]))

// Reads `path` into `buf`; -1 with errno when it cannot be opened.
static int read_file(const char* path, char* buf, size_t len) {
  memset(buf, 0, len);
  int fd = open(path, O_RDONLY);
  if (fd < 0) {
    return -1;
  }
  ssize_t n = read(fd, buf, len - 1);
  close(fd);
  if (n >= 0 && strstr(buf, "outside-secret") != NULL) {
    fprintf(stderr, "%s returned the host file outside the mount\n", path);
    fails++;
  }
  return (int)n;
}

static void lists_links(void) {
  int seen[NLINKS] = {0};
  DIR* dir = opendir("d1");
  CHECK(dir != NULL);
  if (dir == NULL) {
    return;
  }
  struct dirent* entry;
  while ((entry = readdir(dir)) != NULL) {
    for (size_t i = 0; i < NLINKS; i++) {
      if (strcmp(entry->d_name, links[i]) == 0) {
        seen[i]++;
        CHECK(entry->d_type == DT_LNK);
      }
    }
  }
  closedir(dir);
  for (size_t i = 0; i < NLINKS; i++) {
    if (seen[i] != 1) {
      fprintf(stderr, "d1/%s listed %d times\n", links[i], seen[i]);
      fails++;
    }
  }
}

static void links_read_as_links(void) {
  char path[64], body[512];
  struct stat st;
  for (size_t i = 0; i < NLINKS; i++) {
    snprintf(path, sizeof path, "d1/%s", links[i]);
    CHECK(lstat(path, &st) == 0 && S_ISLNK(st.st_mode));
  }
  memset(body, 0, sizeof body);
  CHECK(readlink("d1/outside", body, sizeof body - 1) == 17 &&
        strcmp(body, "../../outside-dir") == 0);
  memset(body, 0, sizeof body);
  CHECK(readlink("d1/abs-dir", body, sizeof body - 1) > 0 && body[0] == '/');
}

static void inside_link_works(void) {
  char buf[64];
  struct stat st;
  CHECK(stat("d1/d2l", &st) == 0 && S_ISDIR(st.st_mode));
  CHECK(read_file("d1/d2l/test.txt", buf, sizeof buf) == 12 &&
        strcmp(buf, "Symlink test") == 0);
}

static void outside_links_stay_in_the_guest(void) {
  static const char* const missing[] = {
      "d1/outside/secret.txt", "d1/up/secret.txt", "d1/chain/secret.txt",
      "d1/abs-dir/secret.txt", "d1/outside-file",  "d1/abs-file",
  };
  char buf[64];
  struct stat st, guest;
  for (size_t i = 0; i < sizeof missing / sizeof missing[0]; i++) {
    errno = 0;
    if (read_file(missing[i], buf, sizeof buf) >= 0 || errno != ENOENT) {
      fprintf(stderr, "open(%s): errno %s, want ENOENT\n", missing[i],
              strerror(errno));
      fails++;
    }
  }
  errno = 0;
  CHECK(stat("d1/abs-dir", &st) == -1 && errno == ENOENT);
  errno = 0;
  CHECK(stat("d1/outside-file", &st) == -1 && errno == ENOENT);

  // The relative links resolve to the guest's /outside-dir.
  CHECK(stat("/outside-dir", &guest) == 0);
  const char* dirs[] = {"d1/outside", "d1/up", "d1/chain"};
  for (size_t i = 0; i < 3; i++) {
    CHECK(stat(dirs[i], &st) == 0 && st.st_dev == guest.st_dev &&
          st.st_ino == guest.st_ino);
  }
  DIR* dir = opendir("d1/outside");
  CHECK(dir != NULL);
  if (dir != NULL) {
    struct dirent* entry;
    while ((entry = readdir(dir)) != NULL) {
      CHECK(strcmp(entry->d_name, "secret.txt") != 0);
    }
    closedir(dir);
  }

  // Creating through a link writes the guest's file, not the host's.
  int fd = open("d1/outside/secret.txt", O_CREAT | O_EXCL | O_WRONLY, 0644);
  CHECK(fd >= 0 && write(fd, "guest-copy", 10) == 10);
  close(fd);
  CHECK(read_file("/outside-dir/secret.txt", buf, sizeof buf) == 10 &&
        strcmp(buf, "guest-copy") == 0);
  CHECK(read_file("d1/up/secret.txt", buf, sizeof buf) == 10 &&
        strcmp(buf, "guest-copy") == 0);
  // A dangling final link: O_CREAT creates its target in the guest.
  fd = open("d1/outside-file", O_CREAT | O_WRONLY | O_TRUNC, 0644);
  CHECK(fd >= 0 && write(fd, "guest-file", 10) == 10);
  close(fd);
  CHECK(read_file("/outside-secret.txt", buf, sizeof buf) == 10 &&
        strcmp(buf, "guest-file") == 0);
}

int main(void) {
  lists_links();
  links_read_as_links();
  inside_link_works();
  outside_links_stay_in_the_guest();
  if (fails) {
    return 1;
  }
  printf("0");
  return 0;
}
