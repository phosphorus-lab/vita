#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <langinfo.h>
#include <limits.h>
#include <locale.h>
#include <poll.h>
#include <spawn.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/ioctl.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#define BINDING(name) const char *__vita_std_##name(const char *input, size_t length, size_t *out)

typedef struct {
    const char *data;
    size_t length;
} Text;

int __vita_host_argc;
char **__vita_host_argv;
/* Vita copies each result before releasing this scratch allocation. */
static _Thread_local char *retained;

void __vita_host_release(void) {
    if (retained) {
        free(retained);
        retained = NULL;
    }
}

static _Noreturn void fail(const char *message) {
    fprintf(stderr, "vita: %s\n", message);
    exit(1);
}

static _Noreturn void system_error(const char *operation, const char *path, int error) {
    fprintf(stderr, "vita: %s '%s': %s\n", operation, path, strerror(error));
    exit(1);
}

static void *allocate(size_t size) {
    void *buffer = malloc(size);
    if (!buffer) fail("out of memory");
    return buffer;
}

static bool utf8(Text text) {
    const unsigned char *bytes = (const unsigned char *)text.data;
    for (size_t i = 0; i < text.length;) {
        unsigned char lead = bytes[i++];
        if (lead < 0x80) continue;
        size_t trailing;
        unsigned char lower = 0x80;
        unsigned char upper = 0xbf;
        if (lead >= 0xc2 && lead <= 0xdf) {
            trailing = 1;
        } else if (lead >= 0xe0 && lead <= 0xef) {
            trailing = 2;
            if (lead == 0xe0) lower = 0xa0;
            if (lead == 0xed) upper = 0x9f;
        } else if (lead >= 0xf0 && lead <= 0xf4) {
            trailing = 3;
            if (lead == 0xf0) lower = 0x90;
            if (lead == 0xf4) upper = 0x8f;
        } else {
            return false;
        }
        if (trailing > text.length - i || bytes[i] < lower || bytes[i] > upper) return false;
        for (++i; --trailing; ++i) {
            if (bytes[i] < 0x80 || bytes[i] > 0xbf) return false;
        }
    }
    return true;
}

static const char *result(Text value, size_t *out) {
    *out = value.length;
    return value.data;
}

static const char *literal(const char *value, size_t *out) {
    return result((Text){value, strlen(value)}, out);
}

/* The text bridge copies the bytes before returning to the Vita caller. */
static const char *owned(char *value, size_t length, size_t *out) {
    retained = value;
    return result((Text){value, length}, out);
}

static const char *integer_result(int value, size_t *out) {
    char text[32];
    int length = snprintf(text, sizeof text, "%d", value);
    char *buffer = allocate((size_t)length);
    memcpy(buffer, text, (size_t)length);
    return owned(buffer, (size_t)length, out);
}

static char *string(Text text) {
    if (memchr(text.data, '\0', text.length)) fail("unexpected NUL in a path or operating system argument");
    char *buffer = allocate(text.length + 1);
    memcpy(buffer, text.data, text.length);
    buffer[text.length] = '\0';
    return buffer;
}

static long integer(Text text) {
    size_t offset = 0;
    bool negative = text.length && text.data[0] == '-';
    if (negative || (text.length && text.data[0] == '+')) ++offset;
    if (offset == text.length) fail("invalid integer argument");

    unsigned long magnitude = 0;
    unsigned long limit = (unsigned long)LONG_MAX + negative;
    for (; offset < text.length; ++offset) {
        unsigned int digit = (unsigned char)text.data[offset] - (unsigned int)'0';
        if (digit > 9 || magnitude > (limit - digit) / 10) fail("invalid integer argument");
        magnitude = magnitude * 10 + digit;
    }
    if (magnitude > LONG_MAX) return LONG_MIN;
    return negative ? -(long)magnitude : (long)magnitude;
}

static Text split(const char *input, size_t length, Text *rest) {
    const char *separator = memchr(input, '\0', length);
    if (!separator) fail("missing host argument separator");
    size_t first = (size_t)(separator - input);
    *rest = (Text){separator + 1, length - first - 1};
    return (Text){input, first};
}

/* A length prefix lets either text operand contain NUL. */
static Text split_sized(Text packed, Text *rest) {
    Text payload;
    size_t size = (size_t)integer(split(packed.data, packed.length, &payload));
    if (size > payload.length) fail("invalid length-prefixed text");
    *rest = (Text){payload.data + size, payload.length - size};
    return (Text){payload.data, size};
}

BINDING(argc) {
    (void)input;
    (void)length;
    return integer_result(__vita_host_argc, out);
}

BINDING(arg) {
    long index = integer((Text){input, length});
    if (index < 0 || index >= __vita_host_argc) return literal("", out);
    const char *value = __vita_host_argv[index];
    if (!utf8((Text){value, strlen(value)})) fail("argument is not valid UTF-8");
    return literal(value, out);
}

BINDING(env) {
    char *key = string((Text){input, length});
    const char *value = getenv(key);
    if (value && !utf8((Text){value, strlen(value)})) fail("environment variable is not valid UTF-8");
    free(key);
    return literal(value ? value : "", out);
}

BINDING(cwd) {
    (void)input;
    (void)length;
    char *directory = getcwd(NULL, 0);
    if (!directory) system_error("cannot read current directory", ".", errno);
    if (!utf8((Text){directory, strlen(directory)})) fail("current directory is not valid UTF-8");
    return owned(directory, strlen(directory), out);
}

BINDING(absolute) {
    char *path = string((Text){input, length});
    char *resolved = realpath(path, NULL);
    if (!resolved) system_error("cannot resolve", path, errno);
    if (!utf8((Text){resolved, strlen(resolved)})) fail("resolved path is not valid UTF-8");
    free(path);
    return owned(resolved, strlen(resolved), out);
}

static const char *path_kind(Text text, mode_t kind, size_t *out) {
    char *path = string(text);
    struct stat metadata;
    int status = stat(path, &metadata);
    if (status < 0 && errno != ENOENT && errno != ENOTDIR) system_error("cannot inspect", path, errno);
    free(path);
    return literal(status == 0 && (!kind || (metadata.st_mode & S_IFMT) == kind) ? "1" : "0", out);
}

BINDING(exists) { return path_kind((Text){input, length}, 0, out); }
BINDING(is_file) { return path_kind((Text){input, length}, S_IFREG, out); }
BINDING(is_dir) { return path_kind((Text){input, length}, S_IFDIR, out); }

static const char *make_directory(Text text, bool allow_existing, size_t *out) {
    char *path = string(text);
    if (mkdir(path, 0777) < 0) {
        int error = errno;
        struct stat metadata;
        if (!allow_existing || error != EEXIST || stat(path, &metadata) < 0 || !S_ISDIR(metadata.st_mode)) {
            system_error("cannot create directory", path, error);
        }
    }
    free(path);
    return literal("", out);
}

BINDING(mkdir) { return make_directory((Text){input, length}, false, out); }
BINDING(ensure_dir) { return make_directory((Text){input, length}, true, out); }

BINDING(read) {
    char *path = string((Text){input, length});
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_NONBLOCK);
    if (fd < 0) system_error("cannot open", path, errno);
    struct stat metadata;
    if (fstat(fd, &metadata) < 0) system_error("cannot inspect", path, errno);
    if (!S_ISREG(metadata.st_mode)) system_error("cannot read regular file", path, EINVAL);
    size_t capacity = 4096;
    char *bytes = allocate(capacity);
    size_t total = 0;
    for (;;) {
        if (total == capacity) {
            if (capacity > (size_t)-1 / 2) fail("file too large to read");
            capacity *= 2;
            bytes = realloc(bytes, capacity);
            if (!bytes) fail("out of memory");
        }
        ssize_t count = read(fd, bytes + total, capacity - total);
        if (count < 0 && errno == EINTR) continue;
        if (count < 0) system_error("cannot read", path, errno);
        if (!count) break;
        total += (size_t)count;
    }
    if (close(fd) < 0) system_error("cannot close", path, errno);
    if (!utf8((Text){bytes, total})) system_error("file is not valid UTF-8", path, EILSEQ);
    free(path);
    return owned(bytes, total, out);
}

static void write_file(int fd, const char *path, const char *unfinished, Text body) {
    size_t position = 0;
    int error = 0;
    while (position < body.length) {
        ssize_t count = write(fd, body.data + position, body.length - position);
        if (count < 0 && errno == EINTR) continue;
        if (count <= 0) {
            error = count < 0 ? errno : EIO;
            break;
        }
        position += (size_t)count;
    }
    if (close(fd) < 0 && !error) error = errno;
    if (error) {
        unlink(unfinished);
        system_error("cannot write", path, error);
    }
}

BINDING(create) {
    Text body;
    char *path = string(split(input, length, &body));
    int fd = open(path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0666);
    if (fd < 0) system_error("cannot create", path, errno);
    write_file(fd, path, path, body);
    free(path);
    return literal("", out);
}

BINDING(replace) {
    Text body;
    Text target = split(input, length, &body);
    char *path = string(target);
    const char *slash = strrchr(path, '/');
    size_t prefix = slash ? (size_t)(slash - path + 1) : 0;
    const char template[] = ".vita-XXXXXX";
    char *temporary = allocate(prefix + sizeof template);
    memcpy(temporary, path, prefix);
    memcpy(temporary + prefix, template, sizeof template);
    int fd = mkstemp(temporary);
    if (fd < 0) system_error("cannot create a temporary file for", path, errno);

    struct stat metadata;
    int error = 0;
    if (lstat(path, &metadata) < 0) {
        if (errno != ENOENT) error = errno;
    } else if (!S_ISREG(metadata.st_mode)) {
        error = EINVAL;
    } else if (fchmod(fd, metadata.st_mode & 0777) < 0) {
        error = errno;
    }
    if (error) {
        close(fd);
        unlink(temporary);
        system_error("cannot prepare replacement for", path, error);
    }

    write_file(fd, path, temporary, body);
    if (rename(temporary, path) < 0) {
        error = errno;
        unlink(temporary);
        system_error("cannot replace", path, error);
    }
    free(temporary);
    free(path);
    return literal("", out);
}

static int terminal_columns(int fd) {
    if (!isatty(fd)) return 0;
    struct winsize size;
    return ioctl(fd, TIOCGWINSZ, &size) == 0 && size.ws_col ? size.ws_col : 80;
}

BINDING(terminal_width) {
    long fd = integer((Text){input, length});
    return integer_result(fd >= 0 && fd <= 2 ? terminal_columns((int)fd) : 0, out);
}

static bool status_supports_utf8(void) {
    locale_t locale = newlocale(LC_CTYPE_MASK, "", (locale_t)0);
    if (!locale) return false;
    bool supported = strcmp(nl_langinfo_l(CODESET, locale), "UTF-8") == 0;
    freelocale(locale);
    return supported;
}

typedef struct {
    Text label;
    int done;
    int total;
} CommandStatus;

static int status_label_bytes(Text label, int columns) {
    size_t bytes = label.length < (size_t)columns ? label.length : (size_t)columns;
    while (bytes && bytes < label.length && ((unsigned char)label.data[bytes] & 0xc0) == 0x80) --bytes;
    return (int)bytes;
}

static void status_frame(CommandStatus status, unsigned frame, bool color, bool unicode) {
    static const char eclipse[][5] = {"🌑", "🌒", "🌓", "🌔", "🌕", "🌖", "🌗", "🌘"};
    static const char ascii[][2] = {"|", "/", "-", "\\"};
    const char *icon = unicode ? eclipse[frame % 8] : ascii[frame % 4];
    int width = terminal_columns(STDERR_FILENO) - 1; // Leave the last column free to avoid autowrap.
    int icon_width = unicode ? 2 : 1;
    const char *tint = color ? "\033[36m" : "";
    const char *reset = color ? "\033[0m" : "";
    // Overwrite in place, then erase only the unused tail of the old line.
    if (status.total > 0) {
        char count[32];
        int count_width = snprintf(count, sizeof count, "%d/%d", status.done, status.total);
        int room = width - count_width - icon_width - 4;
        if (room > 0) {
            int cells = room / 2;
            if (cells > 16) cells = 16;
            if (cells < 4) cells = 0;
            int filled = (long long)status.done * cells / status.total;
            char track[16 * 3 + 4 + 1]; // Up to 16 UTF-8 strokes and a moon.
            char *end = track;
            for (int i = 0; i <= cells; ++i) {
                const char *part = i < filled ? (unicode ? "━" : "=") :
                                   i == filled ? icon : (unicode ? "┄" : "-");
                end = stpcpy(end, part);
            }
            fprintf(stderr, "\r%s%.*s  %s  %s%s\033[K", tint,
                    status_label_bytes(status.label, room - cells), status.label.data, track, count, reset);
        } else {
            fprintf(stderr, "\r%s%s%s\033[K", tint, width >= count_width ? count : "", reset);
        }
    } else if (width > icon_width) {
        fprintf(stderr, "\r%s%s %.*s%s\033[K", tint, icon,
                status_label_bytes(status.label, width - icon_width - 1), status.label.data, reset);
    } else {
        fputs("\r\033[K", stderr);
    }
    fflush(stderr);
}

// Keep complete child output lines above the status. Never paint over an
// unfinished line, even when it arrives in multiple pipe reads.
static void relay_with_status(int fd, CommandStatus display) {
    struct pollfd watch = {.fd = fd, .events = POLLIN};
    unsigned frame = 0;
    bool visible = true;
    bool line_start = true;
    const char *no_color = getenv("NO_COLOR");
    bool color = !no_color || !*no_color;
    bool unicode = status_supports_utf8();
    status_frame(display, frame++, color, unicode);
    while (true) {
        int ready = poll(&watch, 1, line_start ? 100 : -1);
        if (ready < 0 && errno == EINTR) continue;
        if (ready < 0) fail("cannot monitor process output");
        if (!ready) {
            status_frame(display, frame++, color, unicode);
            visible = true;
            continue;
        }
        char data[4096];
        ssize_t n = read(fd, data, sizeof data);
        if (n < 0 && errno == EINTR) continue;
        if (n < 0) fail("cannot read process output");
        if (visible) {
            fputs("\r\033[2K", stderr);
            visible = false;
        }
        if (!n) break;
        fwrite(data, 1, (size_t)n, stderr);
        line_start = data[n - 1] == '\n';
        // A final log line can arrive together with EOF; leave that line as-is.
        if (line_start && !(watch.revents & POLLHUP)) {
            status_frame(display, frame++, color, unicode);
            visible = true;
        }
    }
    close(fd);
}

static const char *command(const char *input, size_t length, size_t *out, CommandStatus display) {
    if (!length || !*input) fail("empty process command");
    size_t count = 1;
    for (size_t i = 0; i < length; ++i) {
        if (!input[i]) ++count;
    }
    char *buffer = allocate(length + 1);
    memcpy(buffer, input, length);
    buffer[length] = '\0';
    char **argv = allocate((count + 1) * sizeof *argv);
    argv[0] = buffer;
    size_t item = 1;
    for (size_t i = 0; i < length; ++i) {
        if (!buffer[i]) argv[item++] = buffer + i + 1;
    }
    argv[item] = NULL;

    if (fflush(NULL) == EOF) system_error("cannot flush output before starting", argv[0], errno);
    pid_t pid;
    int pipefd[2];
    posix_spawn_file_actions_t actions;
    const char *term = getenv("TERM");
    bool show = display.label.length && terminal_columns(STDERR_FILENO) > 0 && !(term && strcmp(term, "dumb") == 0);
    if (show) {
        if (pipe2(pipefd, O_CLOEXEC) < 0) fail("cannot create process output pipe");
        struct stat stdout_stat, stderr_stat;
        bool same_terminal = isatty(STDOUT_FILENO) && fstat(STDOUT_FILENO, &stdout_stat) == 0 &&
                             fstat(STDERR_FILENO, &stderr_stat) == 0 &&
                             stdout_stat.st_rdev == stderr_stat.st_rdev;
        if (posix_spawn_file_actions_init(&actions) ||
            posix_spawn_file_actions_adddup2(&actions, pipefd[1], STDERR_FILENO) ||
            (same_terminal && posix_spawn_file_actions_adddup2(&actions, pipefd[1], STDOUT_FILENO)))
            fail("cannot redirect process output");
    }
    int error = posix_spawnp(&pid, argv[0], show ? &actions : NULL, NULL, argv, environ);
    if (show) {
        posix_spawn_file_actions_destroy(&actions);
        close(pipefd[1]);
        if (error) close(pipefd[0]);
        else relay_with_status(pipefd[0], display);
    }
    if (error) {
        fprintf(stderr, "vita: cannot start '%s': %s\n", argv[0], strerror(error));
        free(argv);
        free(buffer);
        return integer_result(error == ENOENT ? 127 : 126, out);
    }
    int status;
    while (waitpid(pid, &status, 0) < 0) {
        if (errno != EINTR) system_error("cannot wait for", argv[0], errno);
    }
    free(argv);
    free(buffer);
    return integer_result(WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status), out);
}

BINDING(command) {
    return command(input, length, out, (CommandStatus){0});
}

BINDING(command_status) {
    Text args;
    Text label = split(input, length, &args);
    return command(args.data, args.length, out, (CommandStatus){.label = label});
}

BINDING(command_progress) {
    Text rest, args;
    long done = integer(split(input, length, &rest));
    long total = integer(split(rest.data, rest.length, &rest));
    Text label = split(rest.data, rest.length, &args);
    if (total < 1 || total > INT_MAX || done < 0 || done > total) fail("invalid progress counts");
    return command(args.data, args.length, out, (CommandStatus){label, (int)done, (int)total});
}

BINDING(exit) {
    (void)out;
    exit((int)integer((Text){input, length}));
}

BINDING(error) {
    fwrite(input, 1, length, stderr);
    fputc('\n', stderr);
    return literal("", out);
}

BINDING(before) {
    Text text;
    Text sep = split_sized((Text){input, length}, &text);
    const char *match = memmem(text.data, text.length, sep.data, sep.length);
    if (match) text.length = (size_t)(match - text.data);
    return result(text, out);
}

BINDING(after) {
    Text text;
    Text sep = split_sized((Text){input, length}, &text);
    const char *match = memmem(text.data, text.length, sep.data, sep.length);
    if (!match) return literal("", out);
    size_t offset = (size_t)(match - text.data) + sep.length;
    return result((Text){text.data + offset, text.length - offset}, out);
}

BINDING(starts) {
    Text text;
    Text prefix = split_sized((Text){input, length}, &text);
    return literal(prefix.length <= text.length && !memcmp(text.data, prefix.data, prefix.length) ? "1" : "0", out);
}

BINDING(ends) {
    Text text;
    Text suffix = split_sized((Text){input, length}, &text);
    return literal(suffix.length <= text.length &&
                   !memcmp(text.data + text.length - suffix.length, suffix.data, suffix.length) ? "1" : "0", out);
}

/* Text scanning uses byte offsets. Slices must end at UTF-8 boundaries. */
BINDING(slice) {
    Text tail;
    size_t start = (size_t)integer(split(input, length, &tail));
    Text value;
    size_t end = (size_t)integer(split(tail.data, tail.length, &value));
    if (start > end || end > value.length ||
        (start < value.length && ((unsigned char)value.data[start] & 0xc0) == 0x80) ||
        (end < value.length && ((unsigned char)value.data[end] & 0xc0) == 0x80)) {
        fail("invalid UTF-8 slice bounds");
    }
    return result((Text){value.data + start, end - start}, out);
}

static const char *offset_result(size_t value, size_t *out) {
    char text[3 * sizeof value + 1];
    int length = snprintf(text, sizeof text, "%zu", value);
    char *buffer = allocate((size_t)length);
    memcpy(buffer, text, (size_t)length);
    return owned(buffer, (size_t)length, out);
}

BINDING(find_ascii) {
    Text tail;
    size_t start = (size_t)integer(split(input, length, &tail));
    Text value;
    Text needles = split_sized(tail, &value);
    if (start > value.length) fail("invalid search offset");
    size_t i = start;
    for (; i < value.length; ++i) {
        unsigned char byte = (unsigned char)value.data[i];
        if (byte < 0x80 && memchr(needles.data, byte, needles.length)) break;
    }
    return offset_result(i, out);
}

BINDING(find_ascii_control) {
    Text value;
    size_t start = (size_t)integer(split(input, length, &value));
    if (start > value.length) fail("invalid search offset");
    size_t i = start;
    for (; i < value.length; ++i) {
        unsigned char byte = (unsigned char)value.data[i];
        if (byte < 0x20 || byte == 0x7f) break;
    }
    return offset_result(i, out);
}

BINDING(ascii_byte) {
    long byte = integer((Text){input, length});
    if (byte < 0 || byte > 127) fail("invalid ASCII byte");
    char *character = allocate(1);
    *character = (char)byte;
    return owned(character, 1, out);
}

BINDING(executable) {
    (void)input;
    (void)length;
    char *path = realpath("/proc/self/exe", NULL);
    if (!path) system_error("cannot resolve executable", "/proc/self/exe", errno);
    if (!utf8((Text){path, strlen(path)})) fail("executable path is not valid UTF-8");
    return owned(path, strlen(path), out);
}

static bool executable_file(const char *path) {
    struct stat metadata;
    return !stat(path, &metadata) && S_ISREG(metadata.st_mode) && !access(path, X_OK);
}

BINDING(which) {
    char *name = string((Text){input, length});
    char *resolved = NULL;
    if (strchr(name, '/')) {
        if (executable_file(name)) resolved = realpath(name, NULL);
    } else {
        const char *entry = getenv("PATH");
        if (!entry) entry = "/bin:/usr/bin";
        for (;;) {
            const char *colon = strchr(entry, ':');
            size_t prefix = colon ? (size_t)(colon - entry) : strlen(entry);
            char *candidate = allocate(prefix + (prefix != 0) + length + 1);
            memcpy(candidate, entry, prefix);
            if (prefix) candidate[prefix++] = '/';
            memcpy(candidate + prefix, name, length + 1);
            if (executable_file(candidate)) resolved = realpath(candidate, NULL);
            free(candidate);
            if (resolved || !colon) break;
            entry = colon + 1;
        }
    }
    free(name);
    if (!resolved) return literal("", out);
    if (!utf8((Text){resolved, strlen(resolved)})) fail("executable path is not valid UTF-8");
    return owned(resolved, strlen(resolved), out);
}

BINDING(temp_dir) {
    if (!length) fail("missing parent for temporary directory");
    char *parent = string((Text){input, length});
    const char template[] = "/.vita-XXXXXX";
    char *temporary = allocate(length + sizeof template);
    memcpy(temporary, parent, length);
    memcpy(temporary + length, template, sizeof template);
    if (!mkdtemp(temporary)) system_error("cannot create a temporary directory in", parent, errno);
    free(parent);
    return owned(temporary, strlen(temporary), out);
}

BINDING(move_file) {
    Text destination;
    char *from = string(split(input, length, &destination));
    char *to = string(destination);
    if (rename(from, to) < 0) system_error("cannot move file to", to, errno);
    free(from);
    free(to);
    return literal("", out);
}

BINDING(remove_file) {
    char *path = string((Text){input, length});
    if (unlink(path) < 0 && errno != ENOENT) system_error("cannot remove file", path, errno);
    free(path);
    return literal("", out);
}

BINDING(remove_dir) {
    char *path = string((Text){input, length});
    if (rmdir(path) < 0 && errno != ENOENT) system_error("cannot remove directory", path, errno);
    free(path);
    return literal("", out);
}

BINDING(lock_directory) {
    char *path = string((Text){input, length});
    static bool locked;
    if (locked) fail("this process already holds a directory lock");
    int fd = open(path, O_RDONLY | O_CLOEXEC | O_DIRECTORY);
    if (fd < 0) system_error("cannot open directory for locking", path, errno);
    while (flock(fd, LOCK_EX) < 0) {
        if (errno != EINTR) system_error("cannot lock directory", path, errno);
    }
    /* Keep the descriptor open until the process ends. */
    locked = true;
    free(path);
    return literal("", out);
}

BINDING(publish_dir) {
    Text destination;
    char *from = string(split(input, length, &destination));
    char *to = string(destination);
    int error = 0;
    if (renameat2(AT_FDCWD, from, AT_FDCWD, to, RENAME_NOREPLACE) < 0) {
        error = errno;
        fprintf(stderr, "vita: cannot publish directory '%s': %s\n", to, strerror(error));
    }
    free(from);
    free(to);
    return literal(error ? "0" : "1", out);
}

#include "bytes.inc"

#include "services.inc"

#include "net.inc"
#include "sync.inc"
#include "thread.inc"
