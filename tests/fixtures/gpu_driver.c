/* A host-memory CUDA/HIP ABI stand-in for launcher argument and cleanup tests. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static int allocations, modules, contexts, pending, fail_upload;
static int tensor_operation;
static uint64_t rows, inner, columns;
static int token;
int mock_resources(void) { return allocations + modules + contexts + pending; }
void mock_fail_upload(int fail) { fail_upload = fail; }
void mock_tensor(int operation, uint64_t m, uint64_t k, uint64_t n) {
    tensor_operation = operation; rows = m; inner = k; columns = n;
}

static int allocate(void **pointer, size_t size) {
    if (size == 0 || !(*pointer = malloc(size))) return 2;
    allocations++;
    return 0;
}
static int release(void *pointer) {
    if (pending || !pointer) return 3;
    free(pointer);
    allocations--;
    return 0;
}
static int load(void **module, const char *path) {
    if (!path || !*path) return 4;
    *module = &token;
    modules++;
    return 0;
}
static int unload(void *module) {
    if (module != &token || allocations || pending) return 5;
    modules--;
    return 0;
}
static int function(void **kernel, void *module, const char *name) {
    if (module != &token || strcmp(name, "vita_kernel")) return 6;
    *kernel = &token;
    return 0;
}
static void *device_address(void *argument, int cuda) {
    return cuda ? (void *)(uintptr_t)*(uint64_t *)argument : *(void **)argument;
}
static int launch(void *kernel, unsigned gx, unsigned gy, unsigned gz,
                  unsigned bx, unsigned by, unsigned bz, unsigned shared,
                  void *stream, void **args, void **extra, int cuda) {
    if (kernel != &token || bx != 256 || gy != 1 || gz != 1 || by != 1 || bz != 1 || shared || stream || extra)
        return 7;
    uint64_t count = *(uint64_t *)args[1];
    if (gx != count / 256 + (count % 256 != 0)) return 8;
    float *out = device_address(args[0], cuda);
    const float *a = device_address(args[2], cuda);
    if (tensor_operation == 2) {
        if (allocations != 2 || count != rows) return 8;
        for (uint64_t i = 0; i < rows; ++i) {
            float sum = 0;
            for (uint64_t k = 0; k < columns; ++k) sum += a[i * columns + k];
            out[i] = sum;
        }
    } else {
        if (allocations != 3) return 8;
        const float *b = device_address(args[3], cuda);
        if (tensor_operation == 1) {
            if (count != rows * columns) return 8;
            for (uint64_t i = 0; i < rows; ++i) for (uint64_t j = 0; j < columns; ++j) {
                float sum = 0;
                for (uint64_t k = 0; k < inner; ++k) sum += a[i * inner + k] * b[k * columns + j];
                out[i * columns + j] = sum;
            }
        } else if (getenv("VITA_MOCK_GPU_F64")) {
            double *wide_out = device_address(args[0], cuda);
            const double *wide_a = device_address(args[2], cuda);
            const double *wide_b = device_address(args[3], cuda);
            for (uint64_t i = 0; i < count; ++i)
                wide_out[i] = getenv("VITA_MOCK_GPU_ADD") ? wide_a[i] + wide_b[i] : wide_a[i] * wide_b[i] + 1.0;
        } else {
            for (uint64_t i = 0; i < count; ++i)
                out[i] = getenv("VITA_MOCK_GPU_ADD") ? a[i] + b[i] : a[i] * b[i] + 1.0f;
        }
    }
    pending = 1;
    const char *log = getenv("VITA_MOCK_GPU_LAUNCH_LOG");
    if (log) {
        FILE *file = fopen(log, "a");
        if (file) { fprintf(file, "%s %llu\n", cuda ? "cuda" : "hip", (unsigned long long)count); fclose(file); }
    }
    return 0;
}
static int synchronize(void) { pending = 0; return 0; }

int cuInit(unsigned flags) { return flags ? 9 : 0; }
int cuDeviceGet(int *device, int ordinal) { *device = ordinal; return ordinal ? 10 : 0; }
int cuCtxCreate_v2(void **ctx, unsigned flags, int device) {
    if (flags || device) return 11;
    *ctx = &token;
    contexts++;
    return 0;
}
int cuCtxDestroy_v2(void *ctx) {
    if (ctx != &token || allocations || modules || pending) return 12;
    contexts--;
    return 0;
}
int cuModuleLoad(void **module, const char *path) { return load(module, path); }
int cuModuleLoadData(void **module, const void *image) {
    if (!image || !strstr((const char *)image, ".entry vita_kernel")) return 19;
    return load(module, "embedded PTX");
}
int cuModuleUnload(void *module) { return unload(module); }
int cuModuleGetFunction(void **kernel, void *module, const char *name) { return function(kernel, module, name); }
int cuMemAlloc_v2(uint64_t *address, size_t size) {
    void *pointer = NULL;
    int code = allocate(&pointer, size);
    *address = (uint64_t)(uintptr_t)pointer;
    return code;
}
int cuMemFree_v2(uint64_t address) { return release((void *)(uintptr_t)address); }
int cuMemcpyHtoD_v2(uint64_t address, const void *host, size_t size) {
    if (fail_upload || getenv("VITA_MOCK_GPU_FAIL_UPLOAD")) return 13;
    memcpy((void *)(uintptr_t)address, host, size);
    return 0;
}
int cuMemcpyDtoH_v2(void *host, uint64_t address, size_t size) {
    if (pending) return 14;
    memcpy(host, (void *)(uintptr_t)address, size);
    return 0;
}
int cuLaunchKernel(void *kernel, unsigned gx, unsigned gy, unsigned gz,
                   unsigned bx, unsigned by, unsigned bz, unsigned shared,
                   void *stream, void **args, void **extra) {
    return launch(kernel, gx, gy, gz, bx, by, bz, shared, stream, args, extra, 1);
}
int cuCtxSynchronize(void) { return synchronize(); }

int hipInit(unsigned flags) { return flags ? 15 : 0; }
int hipSetDevice(int ordinal) { return ordinal ? 16 : 0; }
int hipGetDevice(int *ordinal) { *ordinal = 0; return 0; }
int hipModuleLoad(void **module, const char *path) { return load(module, path); }
int hipModuleLoadData(void **module, const void *image) {
    if (!image || memcmp(image, "\177ELF", 4)) return 20;
    return load(module, "embedded HSA code object");
}
int hipModuleUnload(void *module) { return unload(module); }
int hipModuleGetFunction(void **kernel, void *module, const char *name) { return function(kernel, module, name); }
int hipMalloc(void **pointer, size_t size) { return allocate(pointer, size); }
int hipFree(void *pointer) { return release(pointer); }
int hipMemcpy(void *destination, const void *source, size_t size, int kind) {
    if ((kind == 1 && (fail_upload || getenv("VITA_MOCK_GPU_FAIL_UPLOAD"))) || (kind == 2 && pending)) return 17;
    if (kind != 1 && kind != 2) return 18;
    memcpy(destination, source, size);
    return 0;
}
int hipModuleLaunchKernel(void *kernel, unsigned gx, unsigned gy, unsigned gz,
                         unsigned bx, unsigned by, unsigned bz, unsigned shared,
                         void *stream, void **args, void **extra) {
    return launch(kernel, gx, gy, gz, bx, by, bz, shared, stream, args, extra, 0);
}
int hipDeviceSynchronize(void) { return synchronize(); }

/* The native adapter closes its dynamically loaded driver after every launch. */
__attribute__((destructor)) static void mock_cleanup_log(void) {
    const char *log = getenv("VITA_MOCK_GPU_CLEANUP_LOG");
    if (log) {
        FILE *file = fopen(log, "a");
        if (file) { fprintf(file, "%d\n", mock_resources()); fclose(file); }
    }
}
