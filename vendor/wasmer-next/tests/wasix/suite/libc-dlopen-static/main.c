// The static libc startup hook drains the initializer queue before main.
// See #177: review loader support for static programs.
//#ExpectedStdout: ok
#include <assert.h>
#include <dlfcn.h>
#include <stdio.h>

int main(void) {
  void* handle = dlopen(NULL, RTLD_NOW);
  assert(handle == NULL);
  const char* error = dlerror();
  assert(error && *error);
  puts("ok");
  return 0;
}
