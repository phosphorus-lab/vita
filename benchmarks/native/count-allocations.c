#include <inttypes.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>

// Link with --wrap=malloc,--wrap=free. These workloads are single threaded.
static uint64_t calls, bytes, frees;
extern void *__real_malloc(size_t size);
extern void __real_free(void *pointer);

void *__wrap_malloc(size_t size) {
    calls++;
    bytes += size;
    return __real_malloc(size);
}

void __wrap_free(void *pointer) {
    if (pointer != NULL) frees++;
    __real_free(pointer);
}

__attribute__((destructor)) static void report(void) {
    fprintf(stderr, "malloc_calls=%" PRIu64 " requested_bytes=%" PRIu64
                    " nonnull_frees=%" PRIu64 "\n", calls, bytes, frees);
}
