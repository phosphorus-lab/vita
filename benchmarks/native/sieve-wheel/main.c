#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { BASE_SIZE = 5000, PRIME_CAPACITY = 1300, PERIOD = 1155, SEGMENT_SIZE = 5775 };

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
    // The gaps are measured in odd positions, so a gap of 3 advances by 6.
    const size_t residues[8] = {1, 7, 11, 13, 17, 19, 23, 29};
    const size_t gaps[8] = {3, 2, 1, 2, 1, 2, 3, 1};
    for (size_t prime = 3; prime <= root; prime += 2) {
        if (base[(prime - 3) / 2] != 0) continue;
        if (prime > 11) {
            size_t phase = 0;
            while (residues[phase] != prime % 30) ++phase;
            primes[prime_count] = prime;
            // Store the next odd index and cofactor phase in the same word.
            next[prime_count++] = ((prime * prime - 3) / 2) * 8 + phase;
        }
        for (size_t multiple = prime * prime; multiple <= root; multiple += 2 * prime) {
            base[(multiple - 3) / 2] = 1;
        }
    }

    // Reuse the base sieve as a mask for multiples of 3, 5, 7 and 11.
    for (size_t i = 0; i < PERIOD; ++i) {
        const size_t odd = 2 * i + 3;
        base[i] = odd % 3 == 0 || odd % 5 == 0 || odd % 7 == 0 || odd % 11 == 0;
    }

    const size_t odds = (limit - 1) / 2;
    size_t count = 1;
    size_t active = 0;
    // The mask also excludes the small primes themselves.
    for (size_t small = 3; small <= 11 && small <= limit; small += 2) {
        if (small != 9) ++count;
    }
    int32_t flags[SEGMENT_SIZE];
    for (size_t low = 0; low < odds;) {
        const size_t remaining = odds - low;
        const size_t length = remaining < SEGMENT_SIZE ? remaining : SEGMENT_SIZE;
        const size_t high = low + length;
        while (active < prime_count && next[active] / 8 < high) ++active;

        for (size_t offset = 0; offset < length;) {
            const size_t tail = length - offset;
            const size_t copied = tail < PERIOD ? tail : PERIOD;
            memcpy(flags + offset, base, copied * sizeof(*flags));
            offset += copied;
        }
        for (size_t p = 0; p < active; ++p) {
            size_t index = next[p] / 8 - low;
            size_t phase = next[p] % 8;
            while (index < length) {
                flags[index] = 1;
                index += primes[p] * gaps[phase];
                phase = (phase + 1) % 8;
            }
            next[p] = (low + index) * 8 + phase;
        }
        for (size_t index = 0; index < length; ++index) {
            if (flags[index] == 0) ++count;
        }
        low = high;
    }
    printf("%zu\n", count);
}
