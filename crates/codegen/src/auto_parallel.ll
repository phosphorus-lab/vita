; Hosted x86-64 GNU/Linux. Respect the calling thread's CPU affinity.
declare i32 @sched_getaffinity(i32, i64, ptr)
declare i32 @__sched_cpucount(i64, ptr)

define internal i64 @__vita_auto_count_chunks(ptr %worker, ptr %context, i64 %start, i64 %end, i64 %capacity) {
entry:
  %mask = alloca [16 x i64], align 8
  %tasks = alloca [8 x [5 x i64]], align 8
  %result = alloca i64, align 8
  store [16 x i64] zeroinitializer, ptr %mask, align 8
  %status = call i32 @sched_getaffinity(i32 0, i64 128, ptr %mask)
  %valid = icmp eq i32 %status, 0
  br i1 %valid, label %check_affinity, label %serial
check_affinity:
  %cpus = call i32 @__sched_cpucount(i64 128, ptr %mask)
  %enough = icmp sge i32 %cpus, 2
  br i1 %enough, label %dispatch, label %serial
dispatch:
  %available = zext i32 %cpus to i64
  %many = icmp ugt i64 %available, 8
  %limit = select i1 %many, i64 8, i64 %available
  %small = icmp ult i64 %capacity, %limit
  %chunks = select i1 %small, i64 %capacity, i64 %limit
  %callback = ptrtoint ptr %worker to i64
  %captures = ptrtoint ptr %context to i64
  %storage = ptrtoint ptr %tasks to i64
  %out = ptrtoint ptr %result to i64
  %error = call i64 @__vita_rt_thread_count_chunks(i64 %callback, i64 %captures, i64 %start, i64 %end, i64 %chunks, i64 %storage, i64 %out)
  %ok = icmp eq i64 %error, 0
  br i1 %ok, label %joined, label %serial
joined:
  %sum = load i64, ptr %result
  ret i64 %sum
serial:
  ret i64 -1
}
