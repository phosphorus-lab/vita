#include <stdio.h>
#include <stdlib.h>

typedef size_t Block[256];

static void sort(Block *data, size_t lo, size_t hi) {
    while (hi - lo > 1) {
        size_t pivot_index = lo + (hi - lo) / 2;
        size_t last = hi - 1;
        size_t pivot = data[pivot_index / 256][pivot_index % 256];
        data[pivot_index / 256][pivot_index % 256] = data[last / 256][last % 256];
        size_t at = lo;
        for (size_t i = lo; i < last; ++i) {
            size_t value = data[i / 256][i % 256];
            if (value < pivot) {
                data[i / 256][i % 256] = data[at / 256][at % 256];
                data[at / 256][at % 256] = value;
                ++at;
            }
        }
        data[last / 256][last % 256] = data[at / 256][at % 256];
        data[at / 256][at % 256] = pivot;

        // Recurse on the smaller partition to bound stack depth.
        if (at - lo < hi - at - 1) {
            sort(data, lo, at);
            lo = at + 1;
        } else {
            sort(data, at + 1, hi);
            hi = at;
        }
    }
}

int main(int argc, char **argv) {
    if (argc != 2) return 1;
    char *end;
    size_t size = strtoul(argv[1], &end, 10);
    if (*end || size == 0 || size > 10000000) return 1;
    Block *data = calloc((size + 255) / 256, sizeof(*data));
    if (!data) return 1;

    size_t state = 1;
    for (size_t i = 0; i < size; ++i) {
        state = (state * 48271) % 2147483647;
        data[i / 256][i % 256] = state;
    }

    sort(data, 0, size);
    size_t checksum = 0;
    for (size_t i = 0; i < size; ++i)
        checksum = (checksum + (i + 1) * data[i / 256][i % 256]) % 1000000007;
    printf("%zu\n", checksum);
    free(data);
}
