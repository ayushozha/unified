// Two threads racing to claim the same absent name, both with
// open(O_CREAT | O_EXCL) or one with symlink(): exactly one wins and the
// other fails with EEXIST; on memfs and a host mount.
// See <https://github.com/wasmerio/wasmer/pull/7205>.
//#MappedDirectory: $temp:/host
//#ExpectedStdout: ok

#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <pthread.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>

#define ROUNDS 32

static pthread_barrier_t start;
// The threads use absolute paths: libc resolves relative paths against the
// working directory in a buffer that is shared between threads.
static const char* base;

struct contestant {
  int symlink;
  int errors[ROUNDS];
};

static void* claim_names(void* arg) {
  struct contestant* contestant = arg;
  for (int i = 0; i < ROUNDS; i++) {
    char path[PATH_MAX];
    snprintf(path, sizeof(path), "%s/exclusive-%d", base, i);
    int rc = pthread_barrier_wait(&start);
    assert(rc == 0 || rc == PTHREAD_BARRIER_SERIAL_THREAD);

    if (contestant->symlink) {
      if (symlink("missing-target", path) < 0)
        contestant->errors[i] = errno;
    } else {
      int fd = open(path, O_CREAT | O_EXCL | O_WRONLY, 0600);
      if (fd < 0)
        contestant->errors[i] = errno;
      else
        assert(close(fd) == 0);
    }
  }
  return NULL;
}

static void race(int against_symlink) {
  pthread_t worker;
  struct contestant other = {.symlink = against_symlink};
  struct contestant creator = {0};
  assert(pthread_barrier_init(&start, NULL, 2) == 0);
  assert(pthread_create(&worker, NULL, claim_names, &other) == 0);
  claim_names(&creator);
  assert(pthread_join(worker, NULL) == 0);
  assert(pthread_barrier_destroy(&start) == 0);

  for (int i = 0; i < ROUNDS; i++) {
    int a = creator.errors[i], b = other.errors[i];
    assert((a == 0 && b == EEXIST) || (a == EEXIST && b == 0));
    char path[PATH_MAX];
    snprintf(path, sizeof(path), "%s/exclusive-%d", base, i);
    struct stat st;
    assert(lstat(path, &st) == 0);
    assert(against_symlink && b == 0 ? S_ISLNK(st.st_mode) : S_ISREG(st.st_mode));
    assert(unlink(path) == 0);
  }
}

static void run(const char* dir) {
  base = dir;
  race(0);
  race(1);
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
