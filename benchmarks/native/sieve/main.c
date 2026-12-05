#include <stdio.h>
#include <stdlib.h>

int main(int argc, char **argv) {
    if (argc != 2) return 1;
    char *end;
    size_t limit = strtoul(argv[1], &end, 10);
    if (*end || limit == 0 || limit > 100000000) return 1;

    int base[10001] = {0};
    int segment[4096];
    size_t root = 0;
    while ((root + 1) * (root + 1) <= limit) ++root;
    for (size_t prime = 2; prime * prime <= root; ++prime) {
        if (!base[prime]) {
            for (size_t multiple = prime * prime; multiple <= root; multiple += prime)
                base[multiple] = 1;
        }
    }

    size_t count = 0;
    for (size_t low = 2; low <= limit;) {
        size_t remaining = limit - low + 1;
        size_t length = remaining < 4096 ? remaining : 4096;
        size_t high = low + length;
        for (size_t i = 0; i < length; ++i) segment[i] = 0;

        for (size_t prime = 2; prime <= root && prime * prime < high; ++prime) {
            if (!base[prime]) {
                size_t first = ((low + prime - 1) / prime) * prime;
                size_t square = prime * prime;
                for (size_t multiple = first < square ? square : first;
                     multiple < high; multiple += prime)
                    segment[multiple - low] = 1;
            }
        }

        for (size_t i = 0; i < length; ++i)
            if (!segment[i]) ++count;
        low = high;
    }
    printf("%zu\n", count);
}
