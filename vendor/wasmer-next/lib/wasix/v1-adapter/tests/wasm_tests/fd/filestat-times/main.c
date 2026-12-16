// Timestamp updates are visible through paths, other descriptors, and a child.
// See <https://github.com/wasmerio/wasmer/pull/7035>.
//#BuildEnv: WASIXCC_WASM_EXCEPTIONS=no
//#Config: memfs
//#Args: /tmp
//#ExpectedStdout: PASS
//#Config: host
//#MappedDirectory: $temp:/host-filestat
//#Args: /host-filestat
//#ExpectedStdout: PASS
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>
#include <wasi/api.h>

static const struct timespec initial[2] = {
    {1700000123, 456789123}, {1700000234, 567890234}};
static const struct timespec heartbeat[2] = {
    {1700000123, 456789124}, {1700000234, 567890235}};

static int failures;

// Exercise utimensat semantics through the v1 imports.
static int set_times(int fd, const char* path, const struct timespec times[2],
                     int flags) {
  const __wasi_fstflags_t set[] = {__WASI_FSTFLAGS_ATIM, __WASI_FSTFLAGS_MTIM};
  const __wasi_fstflags_t now[] = {__WASI_FSTFLAGS_ATIM_NOW,
                                  __WASI_FSTFLAGS_MTIM_NOW};
  __wasi_fstflags_t changes = 0;
  __wasi_timestamp_t ns[2] = {0, 0};
  for (int i = 0; i < 2; i++) {
    if (times[i].tv_nsec == UTIME_NOW) {
      changes |= now[i];
    } else if (times[i].tv_nsec != UTIME_OMIT) {
      changes |= set[i];
      ns[i] = (__wasi_timestamp_t)times[i].tv_sec * 1000000000 + times[i].tv_nsec;
    }
  }
  const __wasi_lookupflags_t lookup =
      flags & AT_SYMLINK_NOFOLLOW ? 0 : __WASI_LOOKUPFLAGS_SYMLINK_FOLLOW;
  errno = path ? __wasi_path_filestat_set_times(fd, lookup, path, ns[0], ns[1],
                                              changes)
               : __wasi_fd_filestat_set_times(fd, ns[0], ns[1], changes);
  return errno ? -1 : 0;
}

static void check(int passed, const char* what) {
  if (!passed) {
    fprintf(stderr, "%s (errno %d: %s)\n", what, errno, strerror(errno));
    failures++;
  }
}

#define CHECK(expr) check((expr), #expr)

static int same_time(struct timespec a, struct timespec b) {
  return a.tv_sec == b.tv_sec && a.tv_nsec == b.tv_nsec;
}

static int no_later_than(struct timespec a, struct timespec b) {
  return a.tv_sec < b.tv_sec ||
         (a.tv_sec == b.tv_sec && a.tv_nsec <= b.tv_nsec);
}

static struct stat fd_stat(int fd) {
  struct stat st;
  assert(fstat(fd, &st) == 0);
  return st;
}

static struct stat path_stat(int dir, const char* path, int flags) {
  struct stat st;
  assert(fstatat(dir, path, &st, flags) == 0);
  return st;
}

static void check_times(const char* what, struct stat st,
                        const struct timespec expected[2]) {
  if (!same_time(st.st_atim, expected[0]) ||
      !same_time(st.st_mtim, expected[1])) {
    fprintf(stderr, "%s: got atime %lld.%09ld mtime %lld.%09ld, "
                    "expected %lld.%09ld %lld.%09ld\n",
            what, (long long)st.st_atim.tv_sec, st.st_atim.tv_nsec,
            (long long)st.st_mtim.tv_sec, st.st_mtim.tv_nsec,
            (long long)expected[0].tv_sec, expected[0].tv_nsec,
            (long long)expected[1].tv_sec, expected[1].tv_nsec);
    failures++;
  }
}

static void test_heartbeat(int dir, int lock, int reader) {
  struct stat parent = fd_stat(dir);
  CHECK(set_times(dir, "settings.lock", initial, 0) == 0);
  check_times("directory stat after path set", path_stat(dir, "settings.lock", 0),
              initial);
  check_times("directory fd after path set", fd_stat(reader), initial);

  const struct timespec after_heartbeat[2] = {initial[0], heartbeat[1]};
  int ready[2];
  assert(pipe(ready) == 0);
  pid_t child = fork();
  assert(child >= 0);
  if (child == 0) {
    failures = 0;
    assert(close(ready[1]) == 0);
    char byte;
    assert(read(ready[0], &byte, 1) == 1);
    check_times("child directory stat", path_stat(dir, "settings.lock", 0),
                after_heartbeat);
    check_times("child directory fd opened before update", fd_stat(reader),
                after_heartbeat);
    int reopened = openat(dir, "settings.lock", O_RDONLY | O_DIRECTORY);
    assert(reopened >= 0);
    check_times("child directory fd opened after update", fd_stat(reopened),
                after_heartbeat);
    _exit(failures != 0);
  }

  assert(close(ready[0]) == 0);
  const struct timespec mtime_only[2] = {{0, UTIME_OMIT}, heartbeat[1]};
  CHECK(set_times(dir, "settings.lock", mtime_only, 0) == 0);
  struct stat after = fd_stat(dir);
  CHECK(same_time(after.st_atim, parent.st_atim));
  CHECK(same_time(after.st_mtim, parent.st_mtim));
  assert(write(ready[1], "!", 1) == 1);
  assert(close(ready[1]) == 0);
  int status;
  assert(waitpid(child, &status, 0) == child);
  CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0);

  const struct timespec atime_only[2] = {heartbeat[0], {0, UTIME_OMIT}};
  CHECK(set_times(lock, NULL, atime_only, 0) == 0);
  check_times("directory stat after fd set", path_stat(dir, "settings.lock", 0),
              heartbeat);
  check_times("separate directory fd after fd set", fd_stat(reader), heartbeat);
}

static void test_file(int dir, int file, int reader) {
  struct stat parent = fd_stat(dir);
  CHECK(set_times(dir, "file", initial, 0) == 0);
  check_times("file stat after path set", path_stat(dir, "file", 0), initial);
  check_times("file fd after path set", fd_stat(reader), initial);
  struct stat after = fd_stat(dir);
  CHECK(same_time(after.st_atim, parent.st_atim));
  CHECK(same_time(after.st_mtim, parent.st_mtim));

  const struct timespec atime_only[2] = {heartbeat[0], {0, UTIME_OMIT}};
  const struct timespec after_atime_only[2] = {heartbeat[0], initial[1]};
  CHECK(set_times(dir, "file", atime_only, 0) == 0);
  check_times("file after path atime-only set", fd_stat(reader), after_atime_only);

  CHECK(set_times(file, NULL, heartbeat, 0) == 0);
  check_times("file stat after fd set", path_stat(dir, "file", 0), heartbeat);
  check_times("separate file fd after fd set", fd_stat(reader), heartbeat);

  const struct timespec now[2] = {{0, UTIME_NOW}, heartbeat[1]};
  struct timespec before_time, after_time;
  assert(clock_gettime(CLOCK_REALTIME, &before_time) == 0);
  CHECK(set_times(file, NULL, now, 0) == 0);
  assert(clock_gettime(CLOCK_REALTIME, &after_time) == 0);
  // A host filesystem may use a coarser clock than clock_gettime.
  before_time.tv_sec--;
  after_time.tv_sec++;
  after = fd_stat(reader);
  CHECK(no_later_than(before_time, after.st_atim));
  CHECK(no_later_than(after.st_atim, after_time));
  CHECK(same_time(after.st_mtim, heartbeat[1]));

  struct timespec preserved_atime = after.st_atim;
  const struct timespec mtime_now[2] = {{0, UTIME_OMIT}, {0, UTIME_NOW}};
  CHECK(set_times(file, NULL, mtime_now, 0) == 0);
  assert(clock_gettime(CLOCK_REALTIME, &after_time) == 0);
  after_time.tv_sec++;
  after = fd_stat(reader);
  CHECK(same_time(after.st_atim, preserved_atime));
  CHECK(no_later_than(before_time, after.st_mtim));
  CHECK(no_later_than(after.st_mtim, after_time));
}

static void test_symlink(int dir) {
  CHECK(set_times(dir, "file", initial, 0) == 0);
  assert(symlinkat("file", dir, "link") == 0);
  const struct timespec link_times[2] = {
      {1700000356, 123456789}, {1700000467, 234567890}};
  CHECK(set_times(dir, "link", link_times, AT_SYMLINK_NOFOLLOW) == 0);
  struct stat link = path_stat(dir, "link", AT_SYMLINK_NOFOLLOW);
  CHECK(S_ISLNK(link.st_mode));
  check_times("symlink after nofollow", link, link_times);
  check_times("target after nofollow", path_stat(dir, "file", 0), initial);

  CHECK(set_times(dir, "link", heartbeat, 0) == 0);
  check_times("target after follow", path_stat(dir, "file", 0), heartbeat);
  // Resolving a symlink can update its atime.
  link = path_stat(dir, "link", AT_SYMLINK_NOFOLLOW);
  CHECK(same_time(link.st_mtim, link_times[1]));
  assert(unlinkat(dir, "link", 0) == 0);
}

static void test_errors(int dir) {
  CHECK(set_times(dir, "absent", initial, 0) == -1 && errno == ENOENT);
  CHECK(set_times(-1, NULL, initial, 0) == -1 && errno == EBADF);
  check_times("file after rejected update", path_stat(dir, "file", 0), heartbeat);
}

static void test_filestat_flags(int dir, int file) {
  const __wasi_fstflags_t atime_conflict =
      __WASI_FSTFLAGS_ATIM | __WASI_FSTFLAGS_ATIM_NOW;
  const __wasi_fstflags_t mtime_conflict =
      __WASI_FSTFLAGS_MTIM | __WASI_FSTFLAGS_MTIM_NOW;
  CHECK(__wasi_path_filestat_set_times(dir, 0, "file", 0, 0, atime_conflict) ==
        __WASI_ERRNO_INVAL);
  CHECK(__wasi_fd_filestat_set_times(file, 0, 0, mtime_conflict) ==
        __WASI_ERRNO_INVAL);

  // No SET flags means the supplied values are ignored.
  errno = 0;
  struct stat before = fd_stat(file);
  const struct timespec tick = {0, 20000000};
  assert(nanosleep(&tick, NULL) == 0);
  CHECK(__wasi_path_filestat_set_times(dir, 0, "file", 1, 2, 0) == 0);
  struct stat after_path = fd_stat(file);
  check_times("file after no v1 path SET flags", after_path, heartbeat);
  check(same_time(before.st_ctim, after_path.st_ctim),
        "path set-times changed ctime with both timestamps omitted");

  assert(nanosleep(&tick, NULL) == 0);
  CHECK(__wasi_fd_filestat_set_times(file, 3, 4, 0) == 0);
  struct stat after_fd = fd_stat(file);
  check_times("file after no v1 fd SET flags", after_fd, heartbeat);
  check(same_time(after_path.st_ctim, after_fd.st_ctim),
        "fd set-times changed ctime with both timestamps omitted");
}

int main(int argc, char** argv) {
  assert(argc == 2);
  int dir = open(argv[1], O_RDONLY | O_DIRECTORY);
  assert(dir >= 0);
  assert(mkdirat(dir, "settings.lock", 0700) == 0);
  int lock = openat(dir, "settings.lock", O_RDONLY | O_DIRECTORY);
  int lock_reader = openat(dir, "settings.lock", O_RDONLY | O_DIRECTORY);
  assert(lock >= 0 && lock_reader >= 0);
  int file = openat(dir, "file", O_CREAT | O_EXCL | O_RDWR, 0600);
  int file_reader = openat(dir, "file", O_RDONLY);
  assert(file >= 0 && file_reader >= 0);

  test_heartbeat(dir, lock, lock_reader);
  test_file(dir, file, file_reader);
  test_symlink(dir);
  test_errors(dir);
  test_filestat_flags(dir, file);

  assert(close(file_reader) == 0 && close(file) == 0);
  assert(close(lock_reader) == 0 && close(lock) == 0);
  assert(unlinkat(dir, "file", 0) == 0);
  assert(unlinkat(dir, "settings.lock", AT_REMOVEDIR) == 0);
  assert(close(dir) == 0);
  if (failures) return 1;
  puts("PASS");
  return 0;
}
