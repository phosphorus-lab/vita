#include <execinfo.h>
#include <inttypes.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

extern void *__real_malloc(size_t size);
extern void __real_free(void *pointer);

struct site {
    uintptr_t pc;
    uint64_t calls;
    uint64_t bytes;
};

static struct site allocations[256], frees[256];

static void record(struct site *sites, uintptr_t pc, size_t size) {
    size_t i = (pc >> 2) % 256;
    for (size_t probe = 0; probe < 256; ++probe, i = (i + 1) % 256) {
        if (!sites[i].pc || sites[i].pc == pc) {
            sites[i].pc = pc;
            sites[i].calls++;
            sites[i].bytes += size;
            return;
        }
    }
    abort();
}

static struct site cell_update_callers[256];
static uintptr_t cell_update_allocation_pc;

__attribute__((constructor)) static void configure(void) {
    const char *value = getenv("VITA_CELL_UPDATE_ALLOCATION_PC");
    if (value) cell_update_allocation_pc = strtoull(value, NULL, 16);
}

void *__wrap_malloc(size_t size) {
    uintptr_t pc = (uintptr_t)__builtin_return_address(0);
    record(allocations, pc, size);
    if (pc == cell_update_allocation_pc) {
        void *frames[3];
        if (backtrace(frames, 3) != 3) abort();
        record(cell_update_callers, (uintptr_t)frames[2], size);
    }
    return __real_malloc(size);
}

void __wrap_free(void *pointer) {
    if (pointer) record(frees, (uintptr_t)__builtin_return_address(0), 0);
    __real_free(pointer);
}

__attribute__((destructor)) static void report(void) {
    for (size_t i = 0; i < 256; ++i) {
        if (cell_update_callers[i].pc)
            fprintf(stderr, "caller %" PRIxPTR " %" PRIu64 " %" PRIu64 "\n",
                    cell_update_callers[i].pc, cell_update_callers[i].calls, cell_update_callers[i].bytes);
        if (allocations[i].pc)
            fprintf(stderr, "malloc %" PRIxPTR " %" PRIu64 " %" PRIu64 "\n",
                    allocations[i].pc, allocations[i].calls, allocations[i].bytes);
        if (frees[i].pc)
            fprintf(stderr, "free %" PRIxPTR " %" PRIu64 " 0\n", frees[i].pc, frees[i].calls);
    }
}
