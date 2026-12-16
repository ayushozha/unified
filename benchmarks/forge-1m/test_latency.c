#include "../latency/benchmark_latency.h"
#include <assert.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

int main(void) {
    double samples[10000] = {0};
    char result[512];
    samples[9999] = 4.5;
    size_t n = benchmark_latency_ms(samples, 10000, result, sizeof(result));
    assert(n > 0 && n == strlen(result));
    assert(strstr(result, "\"p99.99\":0"));
    assert(strstr(result, "\"max\":4500000"));

    memset(result, 'X', sizeof(result));
    assert(!benchmark_latency_ms(samples, 10000, result, n));
    assert(!benchmark_latency_ms(NULL, 1, result, sizeof(result)));
    assert(!benchmark_latency_ms(samples, 1, NULL, sizeof(result)));
    assert(!benchmark_latency_ms(samples, 0, result, sizeof(result)));
    assert(!benchmark_latency_ms(samples, SIZE_MAX, result, sizeof(result)));
    assert(result[0] == 'X');
    assert(benchmark_latency_ms(samples, 10000, result, n + 1) == n);
    assert(result[n] == 0 && result[n + 1] == 'X');
    samples[0] = NAN;
    assert(!benchmark_latency_ms(samples, 10000, result, sizeof(result)));
    assert(benchmark_latency_ms(samples + 1, 9, result, sizeof(result)));
    assert(strstr(result, "\"p99.9\":null"));
    puts("C bounds, invalid samples and tail counts passed");
    return 0;
}
