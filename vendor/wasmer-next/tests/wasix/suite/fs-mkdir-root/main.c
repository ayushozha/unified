// mkdir on any spelling of the root fails with EEXIST, so mkdir -p can start
// its walk at /.
// See <https://github.com/wasmerio/wasmer/pull/7211>.
//#ExpectedStdout: PASS

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <sys/stat.h>

static int check_mkdir(const char* path, int expected) {
  int result = mkdirat(AT_FDCWD, path, 0700);
  int error = result == -1 ? errno : 0;
  int expected_result = expected == 0 ? 0 : -1;
  if (result == expected_result && error == expected) {
    return 0;
  }
  fprintf(stderr, "mkdirat(AT_FDCWD, \"%s\") returned %d (errno %d), expected errno %d\n",
          path, result, error, expected);
  return 1;
}

int main(void) {
  const char* roots[] = {"/", "//", "/.", "/./", "///./"};
  int failed = 0;
  for (size_t i = 0; i < sizeof roots / sizeof roots[0]; i++) {
    failed |= check_mkdir(roots[i], EEXIST);
  }

  // Walk the prefixes of mkdir -p /a/b/c twice.
  const char* prefixes[] = {"/a", "/a/b", "/a/b/c"};
  for (int pass = 0; pass < 2; pass++) {
    failed |= check_mkdir("/", EEXIST);
    for (size_t i = 0; i < sizeof prefixes / sizeof prefixes[0]; i++) {
      failed |= check_mkdir(prefixes[i], pass == 0 ? 0 : EEXIST);
    }
  }

  if (failed) {
    return 1;
  }
  puts("PASS");
  return 0;
}
