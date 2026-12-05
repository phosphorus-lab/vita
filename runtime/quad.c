// Stable Rust does not expose a binary128 ABI. Pass its representation through
// pointers, and let the target C compiler select the platform's IEEE operations.
#include <stdint.h>
#include <string.h>
#include <stddef.h>

typedef __float128 Quad;
typedef struct { uint64_t low, high; } Bits;
_Static_assert(sizeof(Quad) == sizeof(Bits), "binary128 ABI");

extern Quad strtof128(const char *, char **);
extern int strfromf128(char *, size_t, const char *, Quad);

static Quad unpack(const Bits *bits) {
    Quad value;
    memcpy(&value, bits, sizeof(value));
    return value;
}

int vita_quad_parse(const char *text, Bits *out) {
    char *end;
    Quad value = strtof128(text, &end);
    if (end == text || *end != '\0' || !__builtin_isfinite(value)) return 0;
    memcpy(out, &value, sizeof(value));
    return 1;
}

void vita_quad_binary(unsigned op, const Bits *left, const Bits *right, Bits *out) {
    Quad a = unpack(left), b = unpack(right), result;
    switch (op) {
        case 0: result = a + b; break;
        case 1: result = a - b; break;
        case 2: result = a * b; break;
        default: result = a / b; break;
    }
    memcpy(out, &result, sizeof(result));
}

int vita_quad_cmp(const Bits *left, const Bits *right) {
    Quad a = unpack(left), b = unpack(right);
    if (a < b) return -1;
    if (a > b) return 1;
    if (a == b) return 0;
    return 2; // unordered
}

int vita_quad_format(char *out, size_t capacity, const Bits *bits) {
    return strfromf128(out, capacity, "%.35e", unpack(bits));
}

extern Quad sqrtf128(Quad);

void vita_quad_sqrt(const Bits *bits, Bits *out) {
    Quad value = sqrtf128(unpack(bits));
    memcpy(out, &value, sizeof(value));
}
