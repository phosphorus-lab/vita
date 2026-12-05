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

define internal ptr @__vita_thread_pair(ptr %worker, i64 %first, i64 %second) {
  %values = alloca [2 x i64], align 8
  %task = alloca [5 x i64], align 8
  %next = getelementptr i64, ptr %values, i64 1
  store i64 %first, ptr %values
  store i64 %second, ptr %next
  %invoke_address = ptrtoint ptr @__vita_thread_invoke to i64
  %worker_address = ptrtoint ptr %worker to i64
  %values_address = ptrtoint ptr %values to i64
  %task_address = ptrtoint ptr %task to i64
  %error = call i64 @__vita_rt_thread_parallel_pair(i64 %invoke_address, i64 %worker_address, i64 %values_address, i64 %task_address)
  %started = icmp eq i64 %error, 0
  br i1 %started, label %joined, label %failed
failed:
  call void @__vita_thread_spawn_failure()
  unreachable
joined:
  %array = call ptr @__vita_array_new(i64 2)
  br label %build
build:
  %index = phi i64 [0, %joined], [1, %build]
  %src = getelementptr i64, ptr %values, i64 %index
  %v = load i64, ptr %src
  %wide = sext i64 %v to i128
  %item = call ptr @__vita_cell_new(i128 %wide, i1 false)
  %slot = call ptr @__vita_array_at(ptr %array, i64 %index)
  %entry = insertvalue {ptr, i1} zeroinitializer, ptr %item, 0
  store {ptr, i1} %entry, ptr %slot
  %done = icmp eq i64 %index, 1
  br i1 %done, label %end, label %build
end:
  ret ptr %array
}
