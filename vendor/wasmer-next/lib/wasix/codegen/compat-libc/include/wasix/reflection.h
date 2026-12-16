#ifndef _WASIX_REFLECTION_H
#define _WASIX_REFLECTION_H

#include <wasix/function_pointer.h>
#include <wasix/value_type.h>

#ifdef __cplusplus
extern "C" {
#endif

#include <stddef.h>

typedef struct {
  /* Non-zero if the signature at this index never changes. */
  uint8_t cacheable;
  uint32_t arguments;
  uint32_t results;
} wasix_reflection_result_t;

/* Returns 0 or -1 with errno set. On EOVERFLOW only the result record is
 * written, so null arrays of zero length probe the counts; both type arrays
 * remain untouched. On EINVAL (not a function, or a type no
 * wasix_value_type_t describes) nothing is written. On EFAULT the result
 * record is untouched, but a type array may be partly or wholly written. */
int wasix_reflect_signature(wasix_function_pointer_t, wasix_value_type_t*,
                            size_t, wasix_value_type_t*, size_t,
                            wasix_reflection_result_t*);

#ifdef __cplusplus
}
#endif
#endif
