#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum { ARRAY_SIZE = 64 };

struct array {
    size_t owners;
    int values[ARRAY_SIZE];
};

static struct array *share(struct array *array) {
    ++array->owners;
    return array;
}

static void release(struct array *array) {
    if (--array->owners == 0) {
        free(array);
    }
}

static void add_at(struct array **owner, size_t index, int delta) {
    struct array *array = *owner;
    if (array->owners > 1) {
        struct array *detached = malloc(sizeof(*detached));
        if (detached == NULL) {
            exit(EXIT_FAILURE);
        }
        detached->owners = 1;
        memcpy(detached->values, array->values, sizeof(array->values));
        release(array);
        *owner = array = detached;
    }
    array->values[index] += delta;
}

int main(int argc, char **argv) {
    if (argc != 2) {
        return EXIT_FAILURE;
    }
    const long limit = strtol(argv[1], NULL, 10);
    struct array *original = malloc(sizeof(*original));
    if (original == NULL) {
        return EXIT_FAILURE;
    }
    original->owners = 1;
    for (size_t index = 0; index < ARRAY_SIZE; ++index) {
        original->values[index] = (int)index + 1;
    }

    int checksum = 0;
    size_t position = 0;
    for (long iteration = 0; iteration < limit; ++iteration) {
        struct array *copy = share(original);
        add_at(&copy, position, 1 + (int)(iteration % 127));
        for (size_t index = 0; index < ARRAY_SIZE; ++index) {
            checksum = (checksum * 33 + original->values[index] + copy->values[index]) % 1000003;
        }
        release(copy);
        position = (position + 17) % ARRAY_SIZE;
    }
    release(original);
    printf("%d\n", checksum);
    return EXIT_SUCCESS;
}
