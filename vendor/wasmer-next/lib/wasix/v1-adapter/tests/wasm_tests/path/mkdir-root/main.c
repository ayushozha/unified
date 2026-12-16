// mkdir on any spelling of the root fails with EEXIST, so mkdir -p can start
// its walk at /. An invalid fd still fails with EBADF first.
// See <https://github.com/wasmerio/wasmer/pull/7211>.
//#ExpectedStdout: PASS

#include <assert.h>
#include <stdio.h>
#include <wasi/api_wasi.h>

static int check_mkdir(__wasi_fd_t fd, const char* path, __wasi_errno_t expected) {
  __wasi_errno_t result = __wasi_path_create_directory(fd, path);
  if (result == expected) {
    return 0;
  }
  fprintf(stderr, "path_create_directory(%u, \"%s\") returned %u, expected %u\n",
          (unsigned)fd, path, (unsigned)result, (unsigned)expected);
  return 1;
}

int main(void) {
  const __wasi_fd_t root_fd = 3;
  uint8_t name[1] = {0};
  assert(__wasi_fd_prestat_dir_name(root_fd, name, sizeof name) == __WASI_ERRNO_SUCCESS);
  assert(name[0] == '/');

  int failed = check_mkdir(1234, "/", __WASI_ERRNO_BADF);

  // Send each spelling directly to the adapter.
  const char* roots[] = {"/", "//", "/.", "/./", "///./", "."};
  for (size_t i = 0; i < sizeof roots / sizeof roots[0]; i++) {
    failed |= check_mkdir(root_fd, roots[i], __WASI_ERRNO_EXIST);
  }

  // Walk the prefixes of mkdir -p /a/b/c twice.
  const char* prefixes[] = {"/a", "/a/b", "/a/b/c"};
  for (int pass = 0; pass < 2; pass++) {
    failed |= check_mkdir(root_fd, "/", __WASI_ERRNO_EXIST);
    for (size_t i = 0; i < sizeof prefixes / sizeof prefixes[0]; i++) {
      failed |= check_mkdir(root_fd, prefixes[i],
                            pass == 0 ? __WASI_ERRNO_SUCCESS : __WASI_ERRNO_EXIST);
    }
  }

  if (failed) {
    return 1;
  }
  puts("PASS");
  return 0;
}
