extern _Thread_local int my_tls_int;

int* address(void) { return &my_tls_int; }

// Makes no call before it reads the variable: nothing has told the loader where this
// thread's copy is but the thread's start block.
void* thread_entry(void* arg) {
  int* seen = arg;
  seen[0] = my_tls_int;
  my_tls_int = 7;
  seen[1] = my_tls_int;
  return &my_tls_int;
}
