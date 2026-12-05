// Hosted runtime for Checked IR primitives. See emit-primitives.sh for the
// embedded LLVM form. All string descriptors use the layout in text.ll.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef unsigned __int128 Wide;
typedef __float128 Quad;
extern Quad strtof128(const char *, char **);
extern int strfromf128(char *, size_t, const char *, Quad);
extern void __vita_fail(const char *, size_t) __attribute__((noreturn));

enum Kind { UNSIGNED, SIGNED, FLOAT32, FLOAT64, FLOAT128, BOOL, CHAR, TEXT };
enum { REF_COUNT_BYTES = 8 };
static const uint64_t owned = UINT64_C(1) << 63;

static void allocation_failure(void) {
    static const char message[] = "vita: allocation failed\n";
    __vita_fail(message, sizeof(message) - 1);
}

static void *allocate(size_t size) {
    void *memory = malloc(size);
    if (!memory) allocation_failure();
    return memory;
}

static uint8_t *new_text(size_t len, Wide *result) {
    if (len >= owned) allocation_failure();
    uint64_t *header = allocate(len + REF_COUNT_BYTES);
    *header = 1;
    uint8_t *data = (uint8_t *)(header + 1);
    *result = ((Wide)(len | owned) << 64) | (uintptr_t)data;
    return data;
}

static int digit(uint8_t byte) {
    return byte >= '0' && byte <= '9';
}

static size_t digits(const uint8_t *s, size_t len, size_t i) {
    while (i < len && digit(s[i])) ++i;
    return i;
}

static int decimal(const uint8_t *s, size_t len) {
    if (!len) return 0;
    size_t begin = s[0] == '+' || s[0] == '-';
    size_t i = digits(s, len, begin);
    size_t count = i - begin;
    if (i < len && s[i] == '.') {
        begin = ++i;
        i = digits(s, len, begin);
        count += i - begin;
    }
    if (!count) return 0;
    if (i < len && (s[i] == 'e' || s[i] == 'E')) {
        ++i;
        if (i < len && (s[i] == '+' || s[i] == '-')) ++i;
        begin = i;
        i = digits(s, len, begin);
        if (i == begin) return 0;
    }
    return i == len;
}

static int parse_integer(const uint8_t *s, size_t len, unsigned bits, int signed_type, Wide *out) {
    if (!len) return 0;
    int negative = s[0] == '-';
    if (negative && !signed_type) return 0;
    size_t i = negative || s[0] == '+';
    if (i == len) return 0;
    Wide maximum = ~(Wide)0 >> (128 - bits + signed_type);
    maximum += negative;
    Wide cutoff = maximum / 10;
    unsigned last = maximum % 10;
    Wide value = 0;
    for (; i < len; ++i) {
        unsigned d = (unsigned)s[i] - '0';
        if (d > 9 || value > cutoff || (value == cutoff && d > last)) return 0;
        value = value * 10 + d;
    }
    *out = negative ? (Wide)0 - value : value;
    return 1;
}

int __vita_primitive_parse(uint64_t address, uint64_t descriptor, unsigned kind, unsigned bits, Wide *out) {
    const uint8_t *s = (const uint8_t *)(uintptr_t)address;
    size_t len = descriptor & ~owned;
    *out = 0;
    switch (kind) {
        case SIGNED:
        case UNSIGNED:
            return parse_integer(s, len, bits, kind == SIGNED, out);
        case BOOL:
            if (len == 4 && memcmp(s, "true", 4) == 0) {
                *out = 1;
                return 1;
            }
            return len == 5 && memcmp(s, "false", 5) == 0;
    }
    if (!decimal(s, len)) return 0;
    char *input = allocate(len + 1);
    memcpy(input, s, len);
    input[len] = 0;
    char *end;
    int finite;
    switch (kind) {
        case FLOAT32: {
            float value = strtof(input, &end);
            finite = __builtin_isfinite(value);
            memcpy(out, &value, sizeof(value));
            break;
        }
        case FLOAT64: {
            double value = strtod(input, &end);
            finite = __builtin_isfinite(value);
            memcpy(out, &value, sizeof(value));
            break;
        }
        default: {
            Quad value = strtof128(input, &end);
            finite = __builtin_isfinite(value);
            memcpy(out, &value, sizeof(value));
        }
    }
    int success = finite && end == input + len;
    free(input);
    return success;
}

unsigned __vita_primitive_whitespace(uint32_t c) {
    // Unicode White_Space, independent of the host locale.
    return (c >= 0x09 && c <= 0x0d) || c == 0x20 || c == 0x85 || c == 0xa0 ||
           c == 0x1680 || (c >= 0x2000 && c <= 0x200a) ||
           c == 0x2028 || c == 0x2029 || c == 0x202f || c == 0x205f || c == 0x3000;
}

static uint32_t decode(const uint8_t *s, size_t *i) {
    uint32_t c = s[(*i)++];
    if (c < 0x80) return c;
    unsigned extra = c < 0xe0 ? 1 : c < 0xf0 ? 2 : 3;
    c &= 0x7f >> (extra + 1);
    while (extra--) c = (c << 6) | (s[(*i)++] & 0x3f);
    return c;
}

void __vita_primitive_trim(uint64_t address, uint64_t descriptor, Wide *out) {
    const uint8_t *s = (const uint8_t *)(uintptr_t)address;
    size_t len = descriptor & ~owned;
    size_t start = 0, end = 0;
    for (size_t i = 0; i < len;) {
        size_t position = i;
        if (!__vita_primitive_whitespace(decode(s, &i))) {
            if (!end) start = position;
            end = i;
        }
    }
    memcpy(new_text(end - start, out), s + start, end - start);
}

size_t __vita_primitive_char_count(uint64_t address, uint64_t descriptor) {
    const uint8_t *s = (const uint8_t *)(uintptr_t)address;
    size_t len = descriptor & ~owned;
    size_t count = 0;
    for (size_t i = 0; i < len; ++i) count += (s[i] & 0xc0) != 0x80;
    return count;
}

unsigned __vita_primitive_contains(uint64_t left, uint64_t left_len, uint64_t right, uint64_t right_len) {
    left_len &= ~owned;
    right_len &= ~owned;
    if (!right_len) return 1;
    if (right_len > left_len) return 0;
    const uint8_t *s = (const uint8_t *)(uintptr_t)left;
    const uint8_t *needle = (const uint8_t *)(uintptr_t)right;
    for (size_t i = 0; i <= left_len - right_len; ++i) {
        if (s[i] == needle[0] && memcmp(s + i, needle, right_len) == 0) return 1;
    }
    return 0;
}

static size_t utf8(char *out, uint32_t c) {
    if (c < 0x80) {
        out[0] = c;
        return 1;
    }
    unsigned len = c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
    for (unsigned i = len - 1; i; --i) {
        out[i] = 0x80 | (c & 0x3f);
        c >>= 6;
    }
    out[0] = (0xf0 << (4 - len)) | c;
    return len;
}

static size_t render(char *out, const uint64_t part[3]) {
    Wide raw = ((Wide)part[1] << 64) | part[0];
    switch (part[2]) {
        case BOOL:
            if (raw) {
                memcpy(out, "true", 4);
                return 4;
            }
            memcpy(out, "false", 5);
            return 5;
        case CHAR:
            return utf8(out, raw);
        case FLOAT32:
        case FLOAT64: {
            double value;
            if (part[2] == FLOAT32) {
                uint32_t bits = part[0];
                float narrow;
                memcpy(&narrow, &bits, sizeof(narrow));
                value = narrow;
            } else {
                memcpy(&value, part, sizeof(value));
            }
            if (__builtin_isnan(value)) {
                memcpy(out, "nan", 3);
                return 3;
            }
            return snprintf(out, 64, part[2] == FLOAT32 ? "%.8e" : "%.16e", value);
        }
        case FLOAT128: {
            Quad value;
            memcpy(&value, &raw, sizeof(value));
            if (__builtin_isnan(value)) {
                memcpy(out, "nan", 3);
                return 3;
            }
            return strfromf128(out, 64, "%.35e", value);
        }
        default: {
            int negative = part[2] == SIGNED && (raw >> 127);
            Wide magnitude = negative ? (Wide)0 - raw : raw;
            char reversed[39];
            size_t size = 0, len = 0;
            do {
                reversed[size++] = '0' + magnitude % 10;
                magnitude /= 10;
            } while (magnitude);
            if (negative) out[len++] = '-';
            while (size) out[len++] = reversed[--size];
            return len;
        }
    }
}

void __vita_primitive_format(const uint64_t parts[][3], size_t count, Wide *out) {
    size_t len = 0, capacity = 0;
    for (size_t i = 0; i < count; ++i) {
        size_t bound = parts[i][2] == TEXT ? parts[i][1] & ~owned : 64;
        if (bound >= owned - capacity) allocation_failure();
        capacity += bound;
    }
    uint8_t *result = new_text(capacity, out);
    for (size_t i = 0; i < count; ++i) {
        if (parts[i][2] == TEXT) {
            const uint8_t *data = (const uint8_t *)(uintptr_t)parts[i][0];
            size_t size = parts[i][1] & ~owned;
            memcpy(result + len, data, size);
            len += size;
        } else {
            len += render((char *)result + len, parts[i]);
        }
    }
    *out = ((Wide)(len | owned) << 64) | (uintptr_t)result;
}
