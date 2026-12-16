// A library loaded at run time reads a TLS variable the main program defines, from a
// thread created after the load, as the first thing that thread does. The loader gives the
// library the variable's address in each thread before the thread runs.
#include <dlfcn.h>
#include <pthread.h>
#include <stdio.h>

_Thread_local int my_tls_int = 42;

int main() {
  void* handle = dlopen("./libside.so", RTLD_NOW | RTLD_GLOBAL);
  if (!handle) {
    fprintf(stderr, "dlopen failed: %s\n", dlerror());
    return 1;
  }
  void* (*thread_entry)(void*) = dlsym(handle, "thread_entry");
  int* (*address)(void) = dlsym(handle, "address");
  if (!thread_entry || !address) {
    fprintf(stderr, "dlsym failed: %s\n", dlerror());
    return 1;
  }

  // The loading thread: the library sees this thread's copy.
  my_tls_int = 100;
  if (address() != &my_tls_int) {
    fprintf(stderr, "the library has another address of the main thread's variable\n");
    return 1;
  }

  // A thread created after the load, starting in the library.
  int seen[2] = {0, 0};
  pthread_t thread;
  if (pthread_create(&thread, NULL, thread_entry, seen) != 0) {
    fprintf(stderr, "pthread_create failed\n");
    return 1;
  }
  void* its_address = NULL;
  pthread_join(thread, &its_address);
  if (its_address == (void*)&my_tls_int) {
    fprintf(stderr, "the thread read the main thread's copy\n");
    return 1;
  }

  printf("main %d thread %d then %d\n", my_tls_int, seen[0], seen[1]);
  return 0;
}
