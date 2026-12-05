; Linux x86-64 pthread mutex and atomic/TLS leaves for runtime/bootstrap/sync.vita.
declare i32 @pthread_mutex_init(ptr, ptr)
declare i32 @pthread_mutex_destroy(ptr)
declare i32 @pthread_mutex_lock(ptr)
declare i32 @pthread_mutex_unlock(ptr)

@.vita.sync.registry = private unnamed_addr constant [52 x i8] c"vita: could not initialize synchronization registry\0A"
@.vita.sync.mutex = private unnamed_addr constant [33 x i8] c"vita: could not initialize mutex\0A"
@.vita.sync.channel = private unnamed_addr constant [35 x i8] c"vita: could not initialize channel\0A"
@.vita.sync.lock = private unnamed_addr constant [46 x i8] c"vita: could not lock synchronization resource\0A"
@.vita.sync.unlock = private unnamed_addr constant [48 x i8] c"vita: could not unlock synchronization resource\0A"
@.vita.sync.invalid = private unnamed_addr constant [47 x i8] c"vita: invalid synchronization queue transition\0A"
@.vita.sync.oom = private unnamed_addr constant [20 x i8] c"vita: out of memory\0A"

define internal void @__vita_sync_host_failure(ptr %message, i64 %length) noreturn {
  call i64 @write(i32 2, ptr %message, i64 %length)
  call void @exit(i32 1)
  unreachable
}

define internal i64 @__vita_raw_sync_allocate(i64 %size) {
  %buffer = call ptr @malloc(i64 %size)
  %ok = icmp ne ptr %buffer, null
  br i1 %ok, label %done, label %fail
fail:
  call void @__vita_sync_host_failure(ptr @.vita.sync.oom, i64 20)
  unreachable
done:
  %address = ptrtoint ptr %buffer to i64
  ret i64 %address
}

define internal void @__vita_raw_sync_lock_init(i64 %address, i64 %kind) {
  %lock = inttoptr i64 %address to ptr
  %result = call i32 @pthread_mutex_init(ptr %lock, ptr null)
  %ok = icmp eq i32 %result, 0
  br i1 %ok, label %done, label %fail
fail:
  switch i64 %kind, label %registry [ i64 1, label %mutex  i64 2, label %channel ]
registry:
  call void @__vita_sync_host_failure(ptr @.vita.sync.registry, i64 52)
  unreachable
mutex:
  call void @__vita_sync_host_failure(ptr @.vita.sync.mutex, i64 33)
  unreachable
channel:
  call void @__vita_sync_host_failure(ptr @.vita.sync.channel, i64 35)
  unreachable
done:
  ret void
}

define internal void @__vita_raw_sync_lock_destroy(i64 %address) {
  %lock = inttoptr i64 %address to ptr
  %result = call i32 @pthread_mutex_destroy(ptr %lock)
  ret void
}

define internal void @__vita_raw_sync_lock(i64 %address) {
  %lock = inttoptr i64 %address to ptr
  %result = call i32 @pthread_mutex_lock(ptr %lock)
  %ok = icmp eq i32 %result, 0
  br i1 %ok, label %done, label %fail
fail:
  call void @__vita_sync_host_failure(ptr @.vita.sync.lock, i64 46)
  unreachable
done:
  ret void
}

define internal void @__vita_raw_sync_unlock(i64 %address) {
  %lock = inttoptr i64 %address to ptr
  %result = call i32 @pthread_mutex_unlock(ptr %lock)
  %ok = icmp eq i32 %result, 0
  br i1 %ok, label %done, label %fail
fail:
  call void @__vita_sync_host_failure(ptr @.vita.sync.unlock, i64 48)
  unreachable
done:
  ret void
}

define internal i64 @__vita_raw_sync_tls_get() {
  %p = load ptr, ptr @__vita_sync_registry, align 8
  %address = ptrtoint ptr %p to i64
  ret i64 %address
}

define internal void @__vita_raw_sync_tls_set(i64 %address) {
  %p = inttoptr i64 %address to ptr
  store ptr %p, ptr @__vita_sync_registry, align 8
  ret void
}

define internal i64 @__vita_raw_sync_unsigned(i64 %value) {
  ret i64 %value
}

define internal i64 @__vita_raw_sync_atomic_load(i64 %address) {
  %p = inttoptr i64 %address to ptr
  %value = load atomic i64, ptr %p seq_cst, align 8
  ret i64 %value
}

define internal void @__vita_raw_sync_atomic_store(i64 %address, i64 %value) {
  %p = inttoptr i64 %address to ptr
  store atomic i64 %value, ptr %p seq_cst, align 8
  ret void
}

define internal i1 @__vita_raw_sync_atomic_cas(i64 %address, i64 %expected, i64 %value) {
  %p = inttoptr i64 %address to ptr
  %pair = cmpxchg ptr %p, i64 %expected, i64 %value seq_cst seq_cst, align 8
  %swapped = extractvalue { i64, i1 } %pair, 1
  ret i1 %swapped
}

define internal void @__vita_raw_sync_invalid_transition() noreturn {
  call void @__vita_sync_host_failure(ptr @.vita.sync.invalid, i64 47)
  unreachable
}
