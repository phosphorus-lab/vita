#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct Node {
    int64_t value;
    struct Node *next;
} Node;

static Node *build(int64_t size) {
    Node *list = NULL;
    for (int64_t index = size; index > 0; --index) {
        Node *node = malloc(sizeof(*node));
        if (!node) exit(1);
        node->value = index;
        node->next = list;
        list = node;
    }
    return list;
}

static int64_t checksum(Node *remaining, int64_t size) {
    int64_t total = 0;
    for (int64_t position = 1; position <= size; ++position) {
        if (!remaining) exit(1);
        total += position * remaining->value;
        Node *next = remaining->next;
        free(remaining);
        remaining = next;
    }
    return total;
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    char *end;
    long long size = strtoll(argv[1], &end, 10);
    if (end == argv[1] || *end || size < 1 || size > 1000000) return 2;
    printf("%" PRId64 "\n", checksum(build(size), size));
}
