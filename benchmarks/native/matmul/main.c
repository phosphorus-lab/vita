#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

int main(int argc, char **argv) {
    if (argc != 2) return 1;
    char *end;
    size_t size = strtoul(argv[1], &end, 10);
    if (*end || size == 0 || size > 1024) return 1;

    double (*a)[size] = malloc(size * sizeof(*a));
    double (*bt)[size] = malloc(size * sizeof(*bt));
    if (!a || !bt) {
        free(a);
        free(bt);
        return 1;
    }
    double left = 1.0;
    double right = 1.0;
    for (size_t i = 0; i < size; ++i) {
        for (size_t j = 0; j < size; ++j) {
            a[i][j] = left;
            bt[i][j] = right;
            left += 1.0;
            right += 1.0;
            if (left == 14.0) left = 1.0;
            if (right == 18.0) right = 1.0;
        }
    }

    double checksum = 0.0;
    double weight = 1.0;
    for (size_t i = 0; i < size; ++i) {
        const double *arow = a[i];
        for (size_t j = 0; j < size; ++j) {
            const double *brow = bt[j];
            double sum = 0.0;
            for (size_t k = 0; k < size; ++k)
                sum += arow[k] * brow[k];
            checksum += weight * sum;
            weight += 1.0;
            if (weight == 8.0) weight = 1.0;
        }
    }
    printf("%llu\n", (unsigned long long)checksum);
    free(a);
    free(bt);
}
