; Hosted x86-64 GNU/Linux. Respect the calling thread's CPU affinity.
declare i32 @sched_getaffinity(i32, i64, ptr)
declare i32 @__sched_cpucount(i64, ptr)

; A successful sample estimates the iterations needed for a 500 us chunk.
; Concurrent invocations may publish different estimates. The value is only
; a scheduling hint and is always bounded by the current call's limits.
define internal i64 @__vita_parallel_now() {
entry:
  %time = alloca { i64, i64 }, align 8
  %status = call i32 @clock_gettime(i32 1, ptr %time)
  %ok = icmp eq i32 %status, 0
  br i1 %ok, label %read, label %unavailable
read:
  %sec = load i64, ptr %time
  %sub = getelementptr i64, ptr %time, i64 1
  %ns = load i64, ptr %sub
  %base = mul i64 %sec, 1000000000
  %ticks = add i64 %base, %ns
  ret i64 %ticks
unavailable:
  ret i64 0
}

define internal i64 @__vita_auto_count_chunks(ptr %grain, ptr %worker, ptr %context, i64 %start, i64 %end, i64 %capacity) {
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
  %upper = select i1 %small, i64 %capacity, i64 %limit
  %trip = sub i64 %end, %start
  %sample = load atomic i64, ptr %grain monotonic, align 8
  %cold = icmp eq i64 %sample, 0
  %divisor = select i1 %cold, i64 1, i64 %sample
  %estimated = udiv i64 %trip, %divisor
  %few = icmp ult i64 %estimated, 2
  %lower = select i1 %few, i64 2, i64 %estimated
  %limited = icmp ult i64 %lower, %upper
  %chunks = select i1 %limited, i64 %lower, i64 %upper
  %before = call i64 @__vita_parallel_now()
  %callback = ptrtoint ptr %worker to i64
  %captures = ptrtoint ptr %context to i64
  %storage = ptrtoint ptr %tasks to i64
  %out = ptrtoint ptr %result to i64
  %error = call i64 @__vita_rt_thread_count_chunks(i64 %callback, i64 %captures, i64 %start, i64 %end, i64 %chunks, i64 %storage, i64 %out)
  %ok = icmp eq i64 %error, 0
  br i1 %ok, label %measure, label %serial
measure:
  %after = call i64 @__vita_parallel_now()
  %started = icmp ne i64 %before, 0
  %advanced = icmp ugt i64 %after, %before
  %valid.time = and i1 %started, %advanced
  br i1 %valid.time, label %learn, label %joined
learn:
  %elapsed = sub i64 %after, %before
  %per.chunk = udiv i64 %trip, %chunks
  ; Clamp before scaling to avoid overflow even with a full-width trip count.
  %huge = icmp ugt i64 %per.chunk, 36893488147419
  %bounded = select i1 %huge, i64 36893488147419, i64 %per.chunk
  %scaled = mul nuw i64 %bounded, 500000
  %next = udiv i64 %scaled, %elapsed
  %zero = icmp eq i64 %next, 0
  %hint = select i1 %zero, i64 1, i64 %next
  store atomic i64 %hint, ptr %grain monotonic, align 8
  br label %joined
joined:
  %sum = load i64, ptr %result
  ret i64 %sum
serial:
  ret i64 -1
}
