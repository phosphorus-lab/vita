// Benchmark driver. The range kernel and all sieve storage are implemented in Vita.
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

struct chunk {
    size_t limit, low, stop, count;
};

static _Thread_local struct chunk *current;
extern int vita_sieve_chunk(void);

void vita_buffer_usize_range(size_t *out, size_t length) {
    if (length != 3) abort();
    out[0] = current->limit;
    out[1] = current->low;
    out[2] = current->stop;
}

void vita_buffer_usize_total(const size_t *in, size_t length) {
    if (length != 1) abort();
    current->count = in[0];
}

static void *run_chunk(void *chunk) {
    current = chunk;
    if (vita_sieve_chunk() != 0) abort();
    return NULL;
}

int main(int argc, char **argv) {
    if (argc != 3) return 1;
    char *end;
    size_t limit = strtoul(argv[1], &end, 10);
    if (*end || !limit || limit > 100000000) return 1;
    size_t n = strtoul(argv[2], &end, 10);
    if (*end || n < 1 || n > 8) return 1;
    size_t odds = (limit - 1) / 2;
    size_t low = 0, total = limit >= 2;
    struct chunk chunks[8];
    pthread_t workers[7];
    for (size_t k = 0; k < n; ++k) {
        size_t stop = low + odds / n + (k < odds % n);
        chunks[k] = (struct chunk){limit, low, stop, 0};
        if (k + 1 < n && pthread_create(&workers[k], NULL, run_chunk, &chunks[k])) return 1;
        low = stop;
    }
    run_chunk(&chunks[n - 1]);
    for (size_t k = 0; k < n; ++k) {
        if (k + 1 < n && pthread_join(workers[k], NULL)) return 1;
        total += chunks[k].count;
    }
    printf("%zu\n", total);
    return 0;
}
