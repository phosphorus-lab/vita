define internal i64 @__vita_thread_invoke(ptr %worker, i64 %input) {
  %wide = sext i64 %input to i128
  %cell = call ptr @__vita_cell_new(i128 %wide, i1 false)
  %argument = insertvalue {ptr, i1} zeroinitializer, ptr %cell, 0
  %result = call {ptr, i1} %worker({ptr, i1} %argument)
  %returned = extractvalue {ptr, i1} %result, 0
  %slot = getelementptr %vita.cell, ptr %returned, i32 0, i32 1
  %value = load i64, ptr %slot, align 8
  call void @__vita_cell_release(ptr %returned)
  ret i64 %value
}

define internal ptr @__vita_thread_group(ptr %worker, ptr %values, i64 %count) {
  %invoke_address = ptrtoint ptr @__vita_thread_invoke to i64
  %worker_address = ptrtoint ptr %worker to i64
  %values_address = ptrtoint ptr %values to i64
  %error = call i64 @__vita_rt_thread_parallel_group(i64 %invoke_address, i64 %worker_address, i64 %values_address, i64 %count)
  %started = icmp eq i64 %error, 0
  br i1 %started, label %joined, label %failed
failed:
  call void @__vita_thread_spawn_failure()
  unreachable
joined:
  %array = call ptr @__vita_array_new(i64 %count)
  br label %build
build:
  %index = phi i64 [0, %joined], [%next, %build]
  %src = getelementptr i64, ptr %values, i64 %index
  %v = load i64, ptr %src
  %wide = sext i64 %v to i128
  %item = call ptr @__vita_cell_new(i128 %wide, i1 false)
  %slot = call ptr @__vita_array_at(ptr %array, i64 %index)
  %entry = insertvalue {ptr, i1} zeroinitializer, ptr %item, 0
  store {ptr, i1} %entry, ptr %slot
  %next = add nuw i64 %index, 1
  %done = icmp eq i64 %next, %count
  br i1 %done, label %end, label %build
end:
  ret ptr %array
}

; Snapshot each i64 before any callbacks can run. Managed references stay
; on the calling thread. An empty logical input produces an empty array.
define internal ptr @__vita_thread_array(ptr %worker, ptr %inputs) {
entry:
  %count = call i64 @__vita_array_length(ptr %inputs)
  %empty = icmp eq i64 %count, 0
  br i1 %empty, label %zero, label %allocate
zero:
  %empty.array = call ptr @__vita_array_new(i64 0)
  ret ptr %empty.array
allocate:
  %bytes = mul nuw i64 %count, 8
  %address = call i64 @__vita_raw_allocate(i64 %bytes)
  %values = inttoptr i64 %address to ptr
  br label %copy
copy:
  %i = phi i64 [0, %allocate], [%next, %copy]
  %slot = call ptr @__vita_array_at(ptr %inputs, i64 %i)
  %cell = load ptr, ptr %slot
  %payload = getelementptr %vita.cell, ptr %cell, i32 0, i32 1
  %value = load i64, ptr %payload, align 8
  %dest = getelementptr i64, ptr %values, i64 %i
  store i64 %value, ptr %dest
  %next = add nuw i64 %i, 1
  %done = icmp eq i64 %next, %count
  br i1 %done, label %run, label %copy
run:
  %result = call ptr @__vita_thread_group(ptr %worker, ptr %values, i64 %count)
  call void @__vita_raw_deallocate(i64 %address)
  ret ptr %result
}
