declare ptr @malloc(i64)
declare void @free(ptr)
declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)
declare i64 @write(i32, ptr, i64)
declare void @exit(i32) noreturn
@.vita.allocation_failure = private unnamed_addr constant [24 x i8] c"vita: allocation failed\0A"
define internal void @__vita_fail(ptr %message, i64 %length) noreturn {
  call i64 @write(i32 2, ptr %message, i64 %length)
  call void @exit(i32 70)
  unreachable
}
