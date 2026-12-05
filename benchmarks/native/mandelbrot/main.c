#include <stdio.h>
#include <stdlib.h>

static int escape(double cr, double ci) {
    double zr = 0.0;
    double zi = 0.0;
    int iteration = 0;
    while (iteration < 100) {
        double zr_squared = zr * zr;
        double zi_squared = zi * zi;
        if (zr_squared + zi_squared > 4.0) break;
        zi = 2.0 * zr * zi + ci;
        zr = zr_squared - zi_squared + cr;
        ++iteration;
    }
    return iteration;
}

static int checksum(double width) {
    double scale = 3.0 / width;
    int total = 0;
    for (double y = 0.0; y < width; y += 1.0) {
        double ci = y * scale - 1.5;
        for (double x = 0.0; x < width; x += 1.0) {
            double cr = x * scale - 2.0;
            total += escape(cr, ci);
        }
    }
    return total;
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    char *end;
    long size = strtol(argv[1], &end, 10);
    if (end == argv[1] || *end || size < 1 || size > 4096) return 2;
    printf("%d\n", checksum((double)size));
}
