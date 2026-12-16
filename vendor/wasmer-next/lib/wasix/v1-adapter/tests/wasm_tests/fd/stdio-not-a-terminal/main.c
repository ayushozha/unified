// Stdio that is not a terminal says so everywhere: isatty fails with ENOTTY, tty_get
// clears its flag, and fdstat, filestat and libc fstat agree on a known type that is not a
// character device, for descriptors 0-2 and their duplicates.
// Originally reported: https://github.com/wasmerio/wasmer/pull/6974
//#ExpectedStdout: ok
#include <assert.h>
#include <errno.h>
#include <stdio.h>
#include <sys/stat.h>
#include <unistd.h>
#include <wasi/api.h>

static int check(int fd, __wasi_filetype_t* filetype) {
  errno = 0;
  int tty = isatty(fd);
  int tty_errno = errno;
  __wasi_fdstat_t fdstat;
  __wasi_filestat_t filestat;
  struct stat st;
  assert(__wasi_fd_fdstat_get(fd, &fdstat) == 0);
  assert(__wasi_fd_filestat_get(fd, &filestat) == 0);
  assert(fstat(fd, &st) == 0);

  int type = fdstat.fs_filetype;
  *filetype = fdstat.fs_filetype;
  if (tty == 0 && tty_errno == ENOTTY &&
      type != __WASI_FILETYPE_CHARACTER_DEVICE &&
      type != __WASI_FILETYPE_UNKNOWN && filestat.filetype == type &&
      !S_ISCHR(st.st_mode) && (st.st_mode & S_IFMT) != 0) {
    return 0;
  }

  fprintf(stderr,
          "fd %d: expected terminal=%d, isatty=%d (errno=%d), fdstat=%d, "
          "filestat=%d, fstat character device=%d\n",
          fd, 0, tty, tty_errno, type, filestat.filetype,
          !!S_ISCHR(st.st_mode));
  return 1;
}

int main(void) {
  __wasi_tty_t tty;
  assert(__wasi_tty_get(&tty) == 0);
  const int tty_flags[] = {tty.stdin_tty, tty.stdout_tty, tty.stderr_tty};

  int failed = 0;
  for (int fd = STDIN_FILENO; fd <= STDERR_FILENO; fd++) {
    if (tty_flags[fd] != 0) {
      fprintf(stderr, "fd %d: expected terminal=0, tty_get=%d\n", fd,
              tty_flags[fd]);
      failed = 1;
    }
    __wasi_filetype_t original_type, copy_type;
    failed |= check(fd, &original_type);

    int copy = dup(fd);
    assert(copy > STDERR_FILENO);
    failed |= check(copy, &copy_type);
    if (copy_type != original_type) {
      fprintf(stderr, "dup(%d): fdstat=%d, original fdstat=%d\n", fd, copy_type,
              original_type);
      failed = 1;
    }
    assert(close(copy) == 0);
  }
  if (!failed)
    puts("ok");
  return failed;
}
