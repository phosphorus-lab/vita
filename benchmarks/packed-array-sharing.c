#define _POSIX_C_SOURCE 200809L
#include <inttypes.h>
#include <stdint.h>
#include <stdio.h>
#include <time.h>

extern int32_t vita_benchmark(void);

#ifdef COUNT_ALLOCATIONS
#include <stdbool.h>
#include <stddef.h>

extern void *__real_malloc(size_t size);

static bool measuring;
static uint64_t calls;
static uint64_t bytes;

void *__wrap_malloc(size_t size) {
    if (measuring) {
        calls++;
        bytes += size;
    }
    return __real_malloc(size);
}

void begin_sample(void) {
    measuring = true;
}

void end_sample(void) {
    measuring = false;
}
#else
#include <stdlib.h>

static struct timespec start;
static struct timespec end;

void begin_sample(void) {
    if (clock_gettime(CLOCK_MONOTONIC, &start) != 0) {
        perror("clock_gettime");
        exit(1);
    }
}

void end_sample(void) {
    if (clock_gettime(CLOCK_MONOTONIC, &end) != 0) {
        perror("clock_gettime");
        exit(1);
    }
}
#endif

int main(void) {
    for (int sample = -1; sample < SAMPLES; sample++) {
#ifdef COUNT_ALLOCATIONS
        calls = 0;
        bytes = 0;
#endif
        int32_t result = vita_benchmark();
        if (result != EXPECTED) {
            fprintf(stderr, "expected %d, got %" PRId32 "\n", EXPECTED, result);
            return 1;
        }
        if (sample < 0) {
            continue;
        }
#ifdef COUNT_ALLOCATIONS
        printf("%" PRIu64 " %" PRIu64 "\n", calls, bytes);
#else
        int64_t elapsed = (end.tv_sec - start.tv_sec) * INT64_C(1000000000)
                        + end.tv_nsec - start.tv_nsec;
        printf("%" PRId64 "\n", elapsed);
#endif
    }
    return 0;
}
