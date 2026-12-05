target triple = "x86_64-unknown-linux-gnu"

declare fp128 @strtof128(ptr, ptr)
declare i32 @strfromf128(ptr, i64, ptr, fp128)
declare fp128 @sqrtf128(fp128)
declare i64 @write(i32, ptr, i64)
declare void @abort() noreturn

declare { i128, i1 } @llvm.sadd.with.overflow.i128(i128, i128)

@.vita.quad.fmt = private constant [6 x i8] c"%.35e\00"

define internal void @__vita_fail(ptr %message, i64 %length) noreturn {
  call i64 @write(i32 2, ptr %message, i64 %length)
  call void @abort()
  unreachable
}

define internal i64 @__vita_raw_quad_load_byte(i64 %address) {
  %ptr = inttoptr i64 %address to ptr
  %value = load i8, ptr %ptr, align 1
  %wide = zext i8 %value to i64
  ret i64 %wide
}

define internal i128 @__vita_raw_quad_load_wide(i64 %address) {
  %ptr = inttoptr i64 %address to ptr
  %bits = load i128, ptr %ptr, align 8
  ret i128 %bits
}

define internal i64 @__vita_raw_quad_from_text(i64 %address, i64 %output) {
  %end = alloca ptr
  %text = inttoptr i64 %address to ptr
  %result = call fp128 @strtof128(ptr %text, ptr %end)
  %bits = bitcast fp128 %result to i128
  %out = inttoptr i64 %output to ptr
  store i128 %bits, ptr %out, align 8
  %suffix = load ptr, ptr %end
  %suffix.word = ptrtoint ptr %suffix to i64
  ret i64 %suffix.word
}

define i32 @vita_quad_parse(ptr %text, ptr %output) {
  %address = ptrtoint ptr %text to i64
  %out = ptrtoint ptr %output to i64
  %valid = call i1 @__vita_rt_quad_parse(i64 %address, i64 %out)
  %status = zext i1 %valid to i32
  ret i32 %status
}

define void @vita_quad_binary(i32 %op, ptr %left, ptr %right, ptr %out) {
  %operation = zext i32 %op to i64
  %a = load i128, ptr %left, align 8
  %b = load i128, ptr %right, align 8
  %result = call i128 @__vita_rt_quad_calculate(i64 %operation, i128 %a, i128 %b)
  store i128 %result, ptr %out, align 8
  ret void
}

define i32 @vita_quad_cmp(ptr %left, ptr %right) {
  %a = load i128, ptr %left, align 8
  %b = load i128, ptr %right, align 8
  %result = call i32 @__vita_rt_quad_compare(i128 %a, i128 %b)
  ret i32 %result
}

define void @vita_quad_sqrt(ptr %input, ptr %out) {
  %bits = load i128, ptr %input, align 8
  %value = bitcast i128 %bits to fp128
  %root = call fp128 @sqrtf128(fp128 %value)
  %result = bitcast fp128 %root to i128
  store i128 %result, ptr %out, align 8
  ret void
}

define i32 @vita_quad_format(ptr %out, i64 %capacity, ptr %input) {
  %bits = load i128, ptr %input, align 8
  %value = bitcast i128 %bits to fp128
  %len = call i32 @strfromf128(ptr %out, i64 %capacity, ptr @.vita.quad.fmt, fp128 %value)
  ret i32 %len
}
