#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { BASE_SIZE = 5000, PRIME_CAPACITY = 1300, SEGMENT_SIZE = 6144 };

int main(int argc, char **argv) {
    if (argc != 2) return 1;
    char *end;
    size_t limit = strtoul(argv[1], &end, 10);
    if (*end || limit == 0 || limit > 100000000) return 1;
    if (limit == 1) {
        puts("0");
        return 0;
    }

    size_t root = 0;
    while ((root + 1) * (root + 1) <= limit) ++root;
    int32_t base[BASE_SIZE] = {0};
    size_t primes[PRIME_CAPACITY];
    size_t next[PRIME_CAPACITY];
    size_t prime_count = 0;
    for (size_t prime = 3; prime <= root; prime += 2) {
        if (base[(prime - 3) / 2] != 0) continue;
        primes[prime_count] = prime;
        next[prime_count++] = (prime * prime - 3) / 2;
        for (size_t multiple = prime * prime; multiple <= root; multiple += 2 * prime) {
            base[(multiple - 3) / 2] = 1;
        }
    }

    const size_t odds = (limit - 1) / 2;
    size_t count = 1;
    size_t active = 0;
    int32_t flags[SEGMENT_SIZE];
    for (size_t low = 0; low < odds;) {
        const size_t remaining = odds - low;
        const size_t length = remaining < SEGMENT_SIZE ? remaining : SEGMENT_SIZE;
        const size_t high = low + length;
        while (active < prime_count && next[active] < high) ++active;

        memset(flags, 0, length * sizeof(*flags));
        for (size_t p = 0; p < active; ++p) {
            size_t index = next[p] - low;
            for (; index < length; index += primes[p]) {
                flags[index] = 1;
            }
            next[p] = low + index;
        }
        for (size_t index = 0; index < length; ++index) {
            if (flags[index] == 0) ++count;
        }
        low = high;
    }
    printf("%zu\n", count);
}
