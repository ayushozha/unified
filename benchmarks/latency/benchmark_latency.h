#ifndef BENCHMARK_LATENCY_H
#define BENCHMARK_LATENCY_H

#include <stddef.h>

/* Returns the JSON length excluding the final NUL, or zero without writing on error.
 * Supply separate initialized input and writable output arrays. */
size_t benchmark_latency_ms(const double *values, size_t count, char *out, size_t capacity);

#endif
