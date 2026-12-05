; Hosted x86-64 GNU/Linux. Respect the calling thread's CPU affinity.
declare i32 @sched_getaffinity(i32, i64, ptr)
declare i32 @__sched_cpucount(i64, ptr)

define internal i64 @__vita_auto_count_pair(ptr %worker, ptr %context) {
entry:
  %mask = alloca [16 x i64], align 8
  %values = alloca [2 x i64], align 8
  %task = alloca [5 x i64], align 8
  store [16 x i64] zeroinitializer, ptr %mask, align 8
  %status = call i32 @sched_getaffinity(i32 0, i64 128, ptr %mask)
  %valid = icmp eq i32 %status, 0
  br i1 %valid, label %capacity, label %serial
capacity:
  %cpus = call i32 @__sched_cpucount(i64 128, ptr %mask)
  %enough = icmp sge i32 %cpus, 2
  br i1 %enough, label %dispatch, label %serial
dispatch:
  %other = getelementptr i64, ptr %values, i64 1
  store i64 0, ptr %values
  store i64 1, ptr %other
  %callback = ptrtoint ptr %worker to i64
  %captures = ptrtoint ptr %context to i64
  %outputs = ptrtoint ptr %values to i64
  %storage = ptrtoint ptr %task to i64
  %error = call i64 @__vita_rt_thread_parallel_pair_scoped(i64 %callback, i64 %captures, i64 %outputs, i64 0, i64 %storage)
  %ok = icmp eq i64 %error, 0
  br i1 %ok, label %joined, label %serial
joined:
  %left = load i64, ptr %values
  %right = load i64, ptr %other
  %sum = add nuw i64 %left, %right
  ret i64 %sum
serial:
  ret i64 -1
}
