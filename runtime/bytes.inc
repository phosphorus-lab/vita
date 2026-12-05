#include <stdint.h>

static const char bytes_hex_alphabet[] = "0123456789abcdef";
static const char bytes_base64_alphabet[] =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

static int bytes_hex_digit(unsigned char digit) {
    if (digit >= '0' && digit <= '9') return digit - '0';
    if (digit >= 'A' && digit <= 'F') return digit - 'A' + 10;
    if (digit >= 'a' && digit <= 'f') return digit - 'a' + 10;
    return -1;
}

static void bytes_hex_pair(char *output, unsigned char value) {
    output[0] = bytes_hex_alphabet[value / 16];
    output[1] = bytes_hex_alphabet[value % 16];
}

static unsigned char bytes_unpack_hex(const char *input) {
    int high = bytes_hex_digit(input[0]);
    int low = bytes_hex_digit(input[1]);
    if (high < 0 || low < 0) fail("invalid internal byte buffer");
    return (unsigned char)(16 * high + low);
}

static size_t bytes_double_length(size_t length, size_t prefix) {
    if (length > (SIZE_MAX - prefix) / 2) fail("byte buffer too large");
    return length * 2 + prefix;
}

BINDING(bytes_hex_normalize) {
    if (length % 2) return literal("-", out);
    if (length == SIZE_MAX) fail("byte buffer too large");
    char *hex = allocate(length + 1);
    hex[0] = '+';
    for (size_t i = 0; i < length; ++i) {
        int digit = bytes_hex_digit(input[i]);
        if (digit < 0) {
            free(hex);
            return literal("-", out);
        }
        hex[i + 1] = bytes_hex_alphabet[digit];
    }
    return owned(hex, length + 1, out);
}

BINDING(bytes_zero) {
    size_t count = 0;
    if (!length) fail("invalid byte buffer length");
    for (size_t i = 0; i < length; ++i) {
        unsigned int digit = (unsigned char)input[i] - (unsigned int)'0';
        if (digit > 9 || count > (SIZE_MAX - digit) / 10) fail("invalid byte buffer length");
        count = count * 10 + digit;
    }
    size_t size = bytes_double_length(count, 0);
    char *bytes = allocate(size ? size : 1);
    memset(bytes, '0', size);
    return owned(bytes, size, out);
}

BINDING(bytes_utf8_encode) {
    size_t size = bytes_double_length(length, 0);
    char *hex = allocate(size ? size : 1);
    for (size_t i = 0; i < length; ++i) bytes_hex_pair(hex + 2 * i, input[i]);
    return owned(hex, size, out);
}

BINDING(bytes_utf8_decode) {
    if (length % 2) fail("invalid internal byte buffer");
    size_t size = length / 2;
    char *decoded = allocate(size + 1);
    decoded[0] = '+';
    for (size_t i = 0; i < size; ++i) decoded[i + 1] = bytes_unpack_hex(input + 2 * i);
    if (!utf8((Text){decoded + 1, size})) {
        free(decoded);
        return literal("-", out);
    }
    return owned(decoded, size + 1, out);
}

BINDING(bytes_base64_encode) {
    if (length % 2) fail("invalid internal byte buffer");
    size_t count = length / 2;
    size_t size = 4 * (count / 3 + (count % 3 != 0));
    char *encoded = allocate(size ? size : 1);
    for (size_t i = 0, j = 0; i < count; i += 3, j += 4) {
        size_t remaining = count - i;
        unsigned int a = bytes_unpack_hex(input + 2 * i);
        unsigned int b = remaining > 1 ? bytes_unpack_hex(input + 2 * (i + 1)) : 0;
        unsigned int c = remaining > 2 ? bytes_unpack_hex(input + 2 * (i + 2)) : 0;
        encoded[j] = bytes_base64_alphabet[a >> 2];
        encoded[j + 1] = bytes_base64_alphabet[((a & 3) << 4) | (b >> 4)];
        encoded[j + 2] = remaining > 1 ? bytes_base64_alphabet[((b & 15) << 2) | (c >> 6)] : '=';
        encoded[j + 3] = remaining > 2 ? bytes_base64_alphabet[c & 63] : '=';
    }
    return owned(encoded, size, out);
}

static int bytes_base64_digit(unsigned char value) {
    if (value >= 'A' && value <= 'Z') return value - 'A';
    if (value >= 'a' && value <= 'z') return value - 'a' + 26;
    if (value >= '0' && value <= '9') return value - '0' + 52;
    if (value == '+') return 62;
    if (value == '/') return 63;
    return -1;
}

BINDING(bytes_base64_decode) {
    if (length % 4) return literal("-", out);
    size_t groups = length / 4;
    if (groups > (SIZE_MAX - 1) / 6) fail("byte buffer too large");
    char *hex = allocate(groups * 6 + 1);
    hex[0] = '+';
    size_t j = 1;
    for (size_t i = 0; i < length; i += 4) {
        int a = bytes_base64_digit(input[i]);
        int b = bytes_base64_digit(input[i + 1]);
        int c = bytes_base64_digit(input[i + 2]);
        int d = bytes_base64_digit(input[i + 3]);
        if (a < 0 || b < 0) goto invalid;
        bytes_hex_pair(hex + j, (unsigned char)((a << 2) | (b >> 4)));
        j += 2;
        if (c >= 0 && d >= 0) {
            bytes_hex_pair(hex + j, (unsigned char)((b << 4) | (c >> 2)));
            bytes_hex_pair(hex + j + 2, (unsigned char)((c << 6) | d));
            j += 4;
            continue;
        }
        if (i + 4 != length || input[i + 3] != '=') goto invalid;
        if (c < 0) {
            if (input[i + 2] != '=' || b % 16) goto invalid;
        } else {
            if (c % 4) goto invalid;
            bytes_hex_pair(hex + j, (unsigned char)((b << 4) | (c >> 2)));
            j += 2;
        }
    }
    return owned(hex, j, out);

invalid:
    free(hex);
    return literal("-", out);
}
