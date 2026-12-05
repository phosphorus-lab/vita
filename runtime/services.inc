#include <stdint.h>
#include <sys/random.h>
#include <time.h>

#define VITA_SERVICE_LIMIT (1024L * 1024L)

/* Tagged replies carry either UTF-8 data or a diagnostic. */
static const char *service_reply(bool ok, Text value, size_t *out) {
    char *buffer = allocate(value.length + 1);
    buffer[0] = ok ? '1' : '0';
    memcpy(buffer + 1, value.data, value.length);
    return owned(buffer, value.length + 1, out);
}

static const char *service_error(const char *message, size_t *out) {
    return service_reply(false, (Text){message, strlen(message)}, out);
}

static const char *service_value(const char *value, size_t *out) {
    return service_reply(true, (Text){value, strlen(value)}, out);
}

static const char *service_number(long value, size_t *out) {
    char buffer[32];
    int length = snprintf(buffer, sizeof buffer, "%ld", value);
    return service_reply(true, (Text){buffer, (size_t)length}, out);
}

static bool env_key(Text key) {
    return key.length && !memchr(key.data, '=', key.length) &&
           !memchr(key.data, '\0', key.length);
}

BINDING(env_lookup) {
    Text name = {input, length};
    if (!env_key(name)) return service_error("invalid environment variable name", out);
    char *key = string(name);
    const char *value = getenv(key);
    free(key);
    if (!value) return service_error("environment variable is unset", out);
    Text text = {value, strlen(value)};
    if (!utf8(text)) return service_error("environment value is not valid UTF-8", out);
    return service_reply(true, text, out);
}

BINDING(env_has) {
    Text name = {input, length};
    if (!env_key(name)) return literal("0", out);
    char *key = string(name);
    bool present = getenv(key) != NULL;
    free(key);
    return literal(present ? "1" : "0", out);
}

BINDING(env_set) {
    Text value;
    Text name = split(input, length, &value);
    if (!env_key(name) || memchr(value.data, '\0', value.length)) return literal("0", out);
    char *key = string(name);
    char *data = string(value);
    int status = setenv(key, data, 1);
    free(data);
    free(key);
    return literal(status == 0 ? "1" : "0", out);
}

BINDING(env_unset) {
    Text name = {input, length};
    if (!env_key(name)) return literal("0", out);
    char *key = string(name);
    int status = unsetenv(key);
    free(key);
    return literal(status == 0 ? "1" : "0", out);
}

static const char *time_clock(clockid_t clock, size_t *out) {
    struct timespec value;
    long nanoseconds;
    if (clock_gettime(clock, &value) != 0) fail("cannot read clock");
    if (__builtin_mul_overflow(value.tv_sec, 1000000000L, &nanoseconds) ||
        __builtin_add_overflow(nanoseconds, value.tv_nsec, &nanoseconds)) {
        fail("clock reading cannot fit in an i64");
    }
    char buffer[32];
    int length = snprintf(buffer, sizeof buffer, "%ld", nanoseconds);
    char *copy = allocate((size_t)length);
    memcpy(copy, buffer, (size_t)length);
    return owned(copy, (size_t)length, out);
}

BINDING(time_wall) { return time_clock(CLOCK_REALTIME, out); }
BINDING(time_monotonic) { return time_clock(CLOCK_MONOTONIC, out); }

BINDING(time_sleep) {
    long nanoseconds = integer((Text){input, length});
    if (nanoseconds < 0) return literal("0", out);
    struct timespec remaining = {nanoseconds / 1000000000L, nanoseconds % 1000000000L};
    while (nanosleep(&remaining, &remaining) < 0) {
        if (errno != EINTR) return literal("0", out);
    }
    return literal("1", out);
}

BINDING(time_utc) {
    time_t seconds = integer((Text){input, length});
    struct tm date;
    if (!gmtime_r(&seconds, &date)) return service_error("UTC date is out of range", out);
    long year = (long)date.tm_year + 1900;
    if (year < 0 || year > 9999) return service_error("UTC year is outside 0000–9999", out);
    char buffer[32];
    snprintf(buffer, sizeof buffer, "%04ld-%02d-%02dT%02d:%02d:%02dZ", year,
             date.tm_mon + 1, date.tm_mday, date.tm_hour, date.tm_min, date.tm_sec);
    return service_value(buffer, out);
}

static bool service_entropy(void *buffer, size_t length) {
    unsigned char *bytes = buffer;
    while (length) {
        ssize_t count = getrandom(bytes, length, 0);
        if (count < 0 && errno == EINTR) continue;
        if (count <= 0) return false;
        bytes += count;
        length -= (size_t)count;
    }
    return true;
}

static const char *service_hex(const unsigned char *bytes, size_t length, size_t *out) {
    static const char digits[] = "0123456789abcdef";
    char *buffer = allocate(length * 2 + 1);
    buffer[0] = '1';
    for (size_t i = 0; i < length; ++i) {
        buffer[1 + i * 2] = digits[bytes[i] >> 4];
        buffer[2 + i * 2] = digits[bytes[i] & 15];
    }
    return owned(buffer, length * 2 + 1, out);
}

BINDING(random_secure) {
    long size = integer((Text){input, length});
    if (size < 0 || size > VITA_SERVICE_LIMIT) return service_error("random byte count is out of range", out);
    if (!size) return literal("1", out);
    unsigned char *bytes = allocate((size_t)size);
    bool ok = service_entropy(bytes, (size_t)size);
    const char *reply = ok ? service_hex(bytes, (size_t)size, out)
                           : service_error("cannot read secure random bytes", out);
    free(bytes);
    return reply;
}
