#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
void *__real_malloc(size_t);
void __real_free(void *);
int __real_clock_gettime(clockid_t, struct timespec *);
static unsigned phase;
static unsigned long requests[5], releases[5], bytes[5];
void *__wrap_malloc(size_t n) { ++requests[phase]; bytes[phase] += n; return __real_malloc(n); }
void __wrap_free(void *p) { if (p) ++releases[phase]; __real_free(p); }
int __wrap_clock_gettime(clockid_t clk, struct timespec *at) {
    assert(clk == CLOCK_MONOTONIC && phase < 4);
    ++phase;
    return __real_clock_gettime(clk, at);
}
__attribute__((destructor)) static void report(void) {
    assert(phase == 4);
    for (unsigned i = 0; i < 5; ++i) fprintf(stderr, "%u %lu %lu %lu\n", i, requests[i], bytes[i], releases[i]);
}
