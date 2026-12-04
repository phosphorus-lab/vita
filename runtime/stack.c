// Query the calling thread, including when the interpreter is embedded in a host.
#define _GNU_SOURCE
#include <pthread.h>
#include <stdint.h>

uintptr_t vita_stack_base(void) {
    pthread_attr_t attr;
    if (pthread_getattr_np(pthread_self(), &attr) != 0) return 0;
    void *base;
    size_t size;
    int error = pthread_attr_getstack(&attr, &base, &size);
    pthread_attr_destroy(&attr);
    return error == 0 ? (uintptr_t)base : 0;
}
