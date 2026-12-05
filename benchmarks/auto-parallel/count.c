#include <inttypes.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>

static uint64_t count(uint64_t start, uint64_t end, uint64_t modulus) {
    uint64_t matches = 0;
    for (uint64_t i = start; i < end; ++i)
        matches += (i * i + i) % modulus < 1234;
    return matches;
}

#ifdef MANUAL_THREADS
struct chunk {
    uint64_t start, end, modulus, matches;
};

static void *count_chunk(void *arg) {
    struct chunk *chunk = arg;
    chunk->matches = count(chunk->start, chunk->end, chunk->modulus);
    return NULL;
}
#endif

int main(int argc, char **argv) {
#ifdef MANUAL_THREADS
    if (argc != 4) return 1;
    uint64_t n = strtoull(argv[3], NULL, 10);
    if (!n || n > 8) return 1;
#else
    if (argc != 3) return 1;
#endif
    uint64_t end = strtoull(argv[1], NULL, 10);
    uint64_t modulus = strtoull(argv[2], NULL, 10);
    if (!modulus || end > UINT32_MAX) return 1;
#ifdef MANUAL_THREADS
    struct chunk chunks[8];
    pthread_t workers[7];
    uint64_t edge = 0;
    for (uint64_t k = 0; k < n; ++k) {
        uint64_t next = edge + end / n + (k < end % n);
        chunks[k] = (struct chunk){edge, next, modulus, 0};
        edge = next;
        if (k + 1 < n && pthread_create(&workers[k], NULL, count_chunk, &chunks[k])) return 1;
    }
    count_chunk(&chunks[n - 1]);
    uint64_t matches = chunks[n - 1].matches;
    for (uint64_t k = 0; k + 1 < n; ++k) {
        if (pthread_join(workers[k], NULL)) return 1;
        matches += chunks[k].matches;
    }
#else
    uint64_t matches = count(0, end, modulus);
#endif
    printf("%" PRIu64 "\n", matches);
}
