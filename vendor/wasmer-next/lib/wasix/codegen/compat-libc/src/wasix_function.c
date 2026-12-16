#include <errno.h>
#include <stdint.h>
#include <wasix/call_dynamic.h>
#include <wasix/closure.h>
#include <wasix/reflection.h>

#include "errno_result.h"
#include "wasixv2_ext.h"

/* The host's reflection-result record (ext.wit), 12 bytes in its first
 * version. */
struct host_reflection {
  uint32_t flags;
  uint32_t arguments;
  uint32_t results;
};
#define HOST_REFLECTION_CACHEABLE 0x1
/* call-dynamic-flags: strict is no flag, CALL_DYNAMIC_LAX is 0x2. */
#define HOST_CALL_DYNAMIC_LAX 0x2

int wasix_call_dynamic(wasix_function_pointer_t function, void* values,
                       size_t values_len, void* results, size_t results_len,
                       bool strict) {
  return wasix_compat_result(__wasixv2_ext_call_dynamic(
      function, values, values_len, results, results_len,
      strict ? 0 : HOST_CALL_DYNAMIC_LAX));
}

int wasix_reflect_signature(wasix_function_pointer_t function,
                            wasix_value_type_t* arguments, size_t arguments_len,
                            wasix_value_type_t* results, size_t results_len,
                            wasix_reflection_result_t* result) {
  struct host_reflection host = {0};
  long r =
      __wasixv2_ext_reflect_signature(function, arguments, arguments_len,
                                      results, results_len, &host, sizeof host);
  if (r == 0 || r == -EOVERFLOW) {
    result->cacheable = (host.flags & HOST_REFLECTION_CACHEABLE) != 0;
    result->arguments = host.arguments;
    result->results = host.results;
  }
  return wasix_compat_result(r);
}

int wasix_closure_allocate(wasix_function_pointer_t* closure) {
  return wasix_compat_result(__wasixv2_ext_closure_allocate(closure));
}

int wasix_closure_prepare(wasix_function_pointer_t backing,
                          wasix_function_pointer_t closure,
                          const wasix_value_type_t* arguments,
                          size_t arguments_len,
                          const wasix_value_type_t* results, size_t results_len,
                          void* env) {
  return wasix_compat_result(__wasixv2_ext_closure_prepare(
      backing, closure, arguments, arguments_len, results, results_len, env));
}

int wasix_closure_free(wasix_function_pointer_t closure) {
  return wasix_compat_result(__wasixv2_ext_closure_free(closure));
}
