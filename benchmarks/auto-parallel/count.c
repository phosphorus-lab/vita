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

#ifdef TWO_THREADS
struct chunk {
    uint64_t end, modulus, matches;
};

static void *count_first_half(void *arg) {
    struct chunk *chunk = arg;
    chunk->matches = count(0, chunk->end, chunk->modulus);
    return NULL;
}
#endif

int main(int argc, char **argv) {
    if (argc != 3) return 1;
    uint64_t end = strtoull(argv[1], NULL, 10);
    uint64_t modulus = strtoull(argv[2], NULL, 10);
    if (!modulus || end > UINT32_MAX) return 1;
#ifdef TWO_THREADS
    struct chunk first = {end / 2, modulus, 0};
    pthread_t worker;
    if (pthread_create(&worker, NULL, count_first_half, &first)) return 1;
    uint64_t matches = count(first.end, end, modulus);
    if (pthread_join(worker, NULL)) return 1;
    matches += first.matches;
#else
    uint64_t matches = count(0, end, modulus);
#endif
    printf("%" PRIu64 "\n", matches);
}
