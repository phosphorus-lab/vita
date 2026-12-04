
@.vita.f128fmt = private constant [6 x i8] c"%.35e\00"
@.vita.f128nan = private constant [3 x i8] c"nan"
declare i32 @strfromf128(ptr, i64, ptr, fp128)
define internal void @__vita_print_f128(i128 %bits) {
entry:
  %n = bitcast i128 %bits to fp128
  %isnan = fcmp uno fp128 %n, %n
  br i1 %isnan, label %nan, label %number
nan:
  call void @__vita_stdout(ptr @.vita.f128nan, i64 3)
  ret void
number:
  %buffer = alloca [64 x i8], align 16
  %len = call i32 @strfromf128(ptr %buffer, i64 63, ptr @.vita.f128fmt, fp128 %n)
  %length = zext i32 %len to i64
  call void @__vita_stdout(ptr %buffer, i64 %length)
  ret void
}
