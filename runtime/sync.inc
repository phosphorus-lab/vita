#include <inttypes.h>
#include <pthread.h>
#include <stdatomic.h>

typedef enum { SYNC_ATOMIC, SYNC_MUTEX, SYNC_CHANNEL } SyncKind;

typedef struct SyncResource {
    int64_t id;
    SyncKind kind;
    size_t references;
    struct SyncResource *next;
    union {
        _Atomic int64_t atomic_value;
        struct {
            pthread_mutex_t lock;
            int64_t value;
        } mutex;
        struct {
            pthread_mutex_t lock;
            size_t capacity;
            size_t head;
            size_t count;
            int64_t *values;
        } queue;
    } state;
} SyncResource;

typedef struct {
    pthread_mutex_t lock;
    int64_t next_id;
    SyncResource *first;
} SyncRegistry;

_Thread_local SyncRegistry *__vita_sync_registry;

static void sync_lock(pthread_mutex_t *mutex) {
    if (pthread_mutex_lock(mutex)) fail("could not lock synchronization resource");
}

static void sync_unlock(pthread_mutex_t *mutex) {
    if (pthread_mutex_unlock(mutex)) fail("could not unlock synchronization resource");
}

void *__vita_sync_create(void) {
    SyncRegistry *registry = allocate(sizeof *registry);
    if (pthread_mutex_init(&registry->lock, NULL)) fail("could not initialize synchronization registry");
    registry->next_id = 0;
    registry->first = NULL;
    return registry;
}

void *__vita_sync_swap(void *registry) {
    SyncRegistry *previous = __vita_sync_registry;
    __vita_sync_registry = registry;
    return previous;
}

void *__vita_sync_current(void) {
    if (!__vita_sync_registry) __vita_sync_registry = __vita_sync_create();
    return __vita_sync_registry;
}

static void sync_free(SyncResource *resource) {
    if (resource->kind == SYNC_MUTEX) pthread_mutex_destroy(&resource->state.mutex.lock);
    if (resource->kind == SYNC_CHANNEL) {
        pthread_mutex_destroy(&resource->state.queue.lock);
        free(resource->state.queue.values);
    }
    free(resource);
}

void __vita_sync_destroy(void *opaque) {
    // The owner calls this only after every scoped worker has joined.
    SyncRegistry *registry = opaque;
    for (SyncResource *item = registry->first; item;) {
        SyncResource *next = item->next;
        sync_free(item);
        item = next;
    }
    pthread_mutex_destroy(&registry->lock);
    free(registry);
}

static const char *sync_number(int64_t value, size_t *out) {
    char text[32];
    int length = snprintf(text, sizeof text, "+%" PRId64, value);
    char *result = allocate((size_t)length);
    memcpy(result, text, (size_t)length);
    return owned(result, (size_t)length, out);
}

static const char *sync_create(SyncRegistry *registry, SyncKind kind, int64_t initial, size_t *out) {
    if (kind == SYNC_CHANNEL && (initial <= 0 || (uint64_t)initial > SIZE_MAX / sizeof(int64_t)))
        return literal("-invalid channel capacity", out);
    SyncResource *resource = allocate(sizeof *resource);
    resource->kind = kind;
    resource->references = 1;
    switch (kind) {
    case SYNC_ATOMIC:
        atomic_init(&resource->state.atomic_value, initial);
        break;
    case SYNC_MUTEX:
        if (pthread_mutex_init(&resource->state.mutex.lock, NULL)) fail("could not initialize mutex");
        resource->state.mutex.value = initial;
        break;
    case SYNC_CHANNEL:
        if (pthread_mutex_init(&resource->state.queue.lock, NULL)) fail("could not initialize channel");
        resource->state.queue.capacity = (size_t)initial;
        resource->state.queue.count = 0;
        resource->state.queue.head = 0;
        resource->state.queue.values = allocate((size_t)initial * sizeof(int64_t));
        break;
    }

    sync_lock(&registry->lock);
    if (registry->next_id == INT64_MAX) {
        sync_unlock(&registry->lock);
        sync_free(resource);
        return literal("-synchronization handle space exhausted", out);
    }
    int64_t id = ++registry->next_id;
    resource->id = id;
    resource->next = registry->first;
    registry->first = resource;
    sync_unlock(&registry->lock);
    return sync_number(id, out);
}

static SyncResource *sync_acquire(SyncRegistry *registry, int64_t id) {
    sync_lock(&registry->lock);
    SyncResource *resource = registry->first;
    while (resource && resource->id != id) resource = resource->next;
    if (resource) ++resource->references;
    sync_unlock(&registry->lock);
    return resource;
}

static void sync_release(SyncRegistry *registry, SyncResource *resource) {
    sync_lock(&registry->lock);
    bool last = --resource->references == 0;
    sync_unlock(&registry->lock);
    if (last) sync_free(resource);
}

static const char *sync_close(SyncRegistry *registry, int64_t id, size_t *out) {
    sync_lock(&registry->lock);
    SyncResource **link = &registry->first;
    while (*link && (*link)->id != id) link = &(*link)->next;
    SyncResource *resource = *link;
    if (resource) *link = resource->next;
    sync_unlock(&registry->lock);
    if (!resource) return literal("-invalid synchronization handle", out);
    sync_release(registry, resource);
    return sync_number(0, out);
}

typedef enum {
    SYNC_LOAD, SYNC_STORE, SYNC_ADD, SYNC_EXCHANGE, SYNC_COMPARE_EXCHANGE, SYNC_SEND, SYNC_RECEIVE
} SyncOperation;

static const char *sync_atomic(SyncResource *resource, SyncOperation operation, int64_t argument,
                              int64_t replacement, size_t *out) {
    _Atomic int64_t *value = &resource->state.atomic_value;
    if (operation == SYNC_LOAD) return sync_number(atomic_load(value), out);
    if (operation == SYNC_STORE) {
        atomic_store(value, argument);
        return sync_number(argument, out);
    }
    if (operation == SYNC_COMPARE_EXCHANGE)
        return sync_number(atomic_compare_exchange_strong(value, &argument, replacement), out);
    int64_t previous = atomic_load(value);
    int64_t updated;
    do {
        if (__builtin_add_overflow(previous, argument, &updated))
            return literal("-synchronized integer overflow", out);
    } while (!atomic_compare_exchange_weak(value, &previous, updated));
    return sync_number(updated, out);
}

static const char *sync_mutex(SyncResource *resource, SyncOperation operation, int64_t argument, size_t *out) {
    sync_lock(&resource->state.mutex.lock);
    int64_t previous = resource->state.mutex.value;
    int64_t result = previous;
    if (operation == SYNC_STORE || operation == SYNC_EXCHANGE) {
        resource->state.mutex.value = argument;
        if (operation == SYNC_STORE) result = argument;
    } else if (operation == SYNC_ADD) {
        if (__builtin_add_overflow(previous, argument, &result)) {
            sync_unlock(&resource->state.mutex.lock);
            return literal("-synchronized integer overflow", out);
        }
        resource->state.mutex.value = result;
    }
    sync_unlock(&resource->state.mutex.lock);
    return sync_number(result, out);
}

static const char *sync_channel(SyncResource *resource, SyncOperation operation, int64_t argument, size_t *out) {
    sync_lock(&resource->state.queue.lock);
    size_t capacity = resource->state.queue.capacity;
    size_t head = resource->state.queue.head;
    size_t count = resource->state.queue.count;
    const char *error = NULL;
    int64_t value = 0;
    if (operation == SYNC_SEND) {
        if (count == capacity) {
            error = "-channel full";
        } else {
            resource->state.queue.values[(head + count) % capacity] = argument;
            ++resource->state.queue.count;
        }
    } else if (count == 0) {
        error = "-channel empty";
    } else {
        value = resource->state.queue.values[head];
        resource->state.queue.head = (head + 1) % capacity;
        --resource->state.queue.count;
    }
    sync_unlock(&resource->state.queue.lock);
    return error ? literal(error, out) : sync_number(value, out);
}

static bool sync_name(Text actual, const char *expected) {
    return actual.length == strlen(expected) && memcmp(actual.data, expected, actual.length) == 0;
}

BINDING(sync) {
    Text rest;
    Text name = split(input, length, &rest);
    int64_t first = integer(split(rest.data, rest.length, &rest));
    int64_t second = integer(split(rest.data, rest.length, &rest));
    int64_t third = integer(rest);
    SyncRegistry *registry = __vita_sync_current();
    if (sync_name(name, "atomic")) return sync_create(registry, SYNC_ATOMIC, first, out);
    if (sync_name(name, "mutex")) return sync_create(registry, SYNC_MUTEX, first, out);
    if (sync_name(name, "channel")) return sync_create(registry, SYNC_CHANNEL, first, out);
    if (sync_name(name, "close")) return sync_close(registry, first, out);

    const struct {
        const char *name;
        SyncKind kind;
        SyncOperation operation;
    } operations[] = {
        {"atomic_load", SYNC_ATOMIC, SYNC_LOAD},
        {"atomic_store", SYNC_ATOMIC, SYNC_STORE},
        {"atomic_add", SYNC_ATOMIC, SYNC_ADD},
        {"atomic_compare_exchange", SYNC_ATOMIC, SYNC_COMPARE_EXCHANGE},
        {"mutex_get", SYNC_MUTEX, SYNC_LOAD},
        {"mutex_set", SYNC_MUTEX, SYNC_STORE},
        {"mutex_add", SYNC_MUTEX, SYNC_ADD},
        {"mutex_swap", SYNC_MUTEX, SYNC_EXCHANGE},
        {"send", SYNC_CHANNEL, SYNC_SEND},
        {"receive", SYNC_CHANNEL, SYNC_RECEIVE},
    };
    for (size_t i = 0; i < sizeof operations / sizeof operations[0]; ++i) {
        if (!sync_name(name, operations[i].name)) continue;
        SyncResource *resource = sync_acquire(registry, first);
        if (!resource) return literal("-invalid synchronization handle", out);
        const char *answer;
        if (resource->kind != operations[i].kind) {
            answer = literal("-wrong synchronization handle kind", out);
        } else if (resource->kind == SYNC_ATOMIC) {
            answer = sync_atomic(resource, operations[i].operation, second, third, out);
        } else if (resource->kind == SYNC_MUTEX) {
            answer = sync_mutex(resource, operations[i].operation, second, out);
        } else {
            answer = sync_channel(resource, operations[i].operation, second, out);
        }
        sync_release(registry, resource);
        return answer;
    }
    fail("unknown synchronization operation");
}
