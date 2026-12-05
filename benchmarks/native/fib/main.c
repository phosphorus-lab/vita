#include <stdio.h>
#include <stdlib.h>

static int fib(int n) {
    if (n < 2) return n;
    return fib(n - 1) + fib(n - 2);
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    char *end;
    long size = strtol(argv[1], &end, 10);
    if (end == argv[1] || *end || size < 0 || size > 46) return 2;
    printf("%d\n", fib((int)size));
}
