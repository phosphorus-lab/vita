; Linux x86-64 pthread and C callback leaves for runtime/bootstrap/thread.vita.
declare i32 @pthread_create(ptr, ptr, ptr, ptr)
declare i32 @pthread_join(i64, ptr)

@.vita.thread.spawn = private unnamed_addr constant [34 x i8] c"vita: could not start Vita worker\0A"
@.vita.thread.join = private unnamed_addr constant [33 x i8] c"vita: could not join Vita worker\0A"

define internal ptr @__vita_thread_start_adapter(ptr %task) {
  %address = ptrtoint ptr %task to i64
  call void @__vita_rt_thread_thread_start(i64 %address)
  ret ptr null
}

define internal i64 @__vita_raw_thread_invoke(i64 %callback, i64 %worker, i64 %value) {
  %fn = inttoptr i64 %callback to ptr
  %worker_ptr = inttoptr i64 %worker to ptr
  %result = call i64 %fn(ptr %worker_ptr, i64 %value)
  ret i64 %result
}

define internal i64 @__vita_raw_thread_spawn(i64 %task, i64 %slot) {
  %opaque = inttoptr i64 %task to ptr
  %thread = inttoptr i64 %slot to ptr
  %result = call i32 @pthread_create(ptr %thread, ptr null, ptr @__vita_thread_start_adapter, ptr %opaque)
  %error = sext i32 %result to i64
  ret i64 %error
}

define internal void @__vita_raw_thread_join(i64 %slot) {
  %thread = inttoptr i64 %slot to ptr
  %id = load i64, ptr %thread, align 8
  %result = call i32 @pthread_join(i64 %id, ptr null)
  %ok = icmp eq i32 %result, 0
  br i1 %ok, label %done, label %fail
fail:
  call void @__vita_sync_host_failure(ptr @.vita.thread.join, i64 33)
  unreachable
done:
  ret void
}

define internal void @__vita_thread_spawn_failure() noreturn {
  call void @__vita_sync_host_failure(ptr @.vita.thread.spawn, i64 34)
  unreachable
}

define internal ptr @__vita_thread_group_adapter(ptr %task) {
  %address = ptrtoint ptr %task to i64
  call void @__vita_rt_thread_group_start(i64 %address)
  ret ptr null
}

define internal i64 @__vita_raw_thread_group_spawn(i64 %task, i64 %slot) {
  %opaque = inttoptr i64 %task to ptr
  %thread = inttoptr i64 %slot to ptr
  %result = call i32 @pthread_create(ptr %thread, ptr null, ptr @__vita_thread_group_adapter, ptr %opaque)
  %error = sext i32 %result to i64
  ret i64 %error
}
