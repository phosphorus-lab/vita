// Each callback receives only a copied integer. Vita allocates the worker's
// argument and result cells on that worker and releases them before returning.
typedef int64_t (*VitaWorkerAdapter)(void *, int64_t);
typedef struct {
    VitaWorkerAdapter invoke;
    void *worker;
    void *registry;
    int64_t value;
} VitaWorker;

static void *vita_thread_start(void *opaque) {
    VitaWorker *task = opaque;
    void *previous = __vita_sync_swap(task->registry);
    task->value = task->invoke(task->worker, task->value);
    __vita_sync_swap(previous);
    return NULL;
}

void __vita_parallel_pair(VitaWorkerAdapter invoke, void *worker, int64_t *values) {
    VitaWorker task = {invoke, worker, __vita_sync_current(), values[0]};
    pthread_t thread;
    if (pthread_create(&thread, NULL, vita_thread_start, &task)) fail("could not start Vita worker");
    values[1] = invoke(worker, values[1]);
    if (pthread_join(thread, NULL)) fail("could not join Vita worker");
    values[0] = task.value;
}

BINDING(thread_count) {
    (void)input; (void)length;
    long count = sysconf(_SC_NPROCESSORS_ONLN);
    char data[32];
    int n = snprintf(data, sizeof data, "%ld", count > 0 ? count : 1);
    char *result = allocate((size_t)n);
    memcpy(result, data, (size_t)n);
    return owned(result, (size_t)n, out);
}
