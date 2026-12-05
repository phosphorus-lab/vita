#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct Node {
    int64_t value;
    struct Node *left;
    struct Node *right;
} Node;

static Node *build(int depth, int64_t value) {
    if (depth < 0) return NULL;
    Node *node = malloc(sizeof(*node));
    if (!node) exit(1);
    node->value = value;
    node->left = build(depth - 1, value * 2);
    node->right = build(depth - 1, value * 2 + 1);
    return node;
}

static int64_t sum(const Node *node) {
    if (!node) return 0;
    return node->value + sum(node->left) + sum(node->right);
}

static void free_tree(Node *node) {
    if (!node) return;
    free_tree(node->left);
    free_tree(node->right);
    free(node);
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    char *end;
    long size = strtol(argv[1], &end, 10);
    if (end == argv[1] || *end || size < 0 || size > 19) return 2;
    Node *tree = build((int)size, 1);
    int64_t checksum = sum(tree);
    free_tree(tree);
    printf("%" PRId64 "\n", checksum);
}
