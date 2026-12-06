; Checked runtime code owns parsing, rendering and descriptor policy. This
; boundary provides the target representations and libc IEEE conversions.
declare float @strtof(ptr, ptr)
declare double @strtod(ptr, ptr)
declare fp128 @strtof128(ptr, ptr)
declare i32 @snprintf(ptr, i64, ptr, ...)

@.vita.primitive.f32 = private constant [5 x i8] c"%.8e\00"
@.vita.primitive.f64 = private constant [6 x i8] c"%.16e\00"
@.vita.primitive.f128 = private constant [6 x i8] c"%.35e\00"

define internal i64 @__vita_raw_load_byte(i64 %address) {
  %ptr = inttoptr i64 %address to ptr
  %byte = load i8, ptr %ptr, align 1
  %word = zext i8 %byte to i64
  ret i64 %word
}

define internal void @__vita_raw_store_byte(i64 %address, i64 %value) {
  %ptr = inttoptr i64 %address to ptr
  %byte = trunc i64 %value to i8
  store i8 %byte, ptr %ptr, align 1
  ret void
}

define internal i128 @__vita_raw_widen_word(i64 %word) {
  %wide = zext i64 %word to i128
  ret i128 %wide
}

define internal i64 @__vita_raw_narrow_word(i128 %wide) {
  %word = trunc i128 %wide to i64
  ret i64 %word
}

define internal i128 @__vita_raw_text_descriptor(i64 %data, i64 %length) {
  %ptr = zext i64 %data to i128
  %tagged = or i64 %length, -9223372036854775808
  %wide = zext i64 %tagged to i128
  %header = shl i128 %wide, 64
  %descriptor = or i128 %ptr, %header
  ret i128 %descriptor
}

define internal void @__vita_raw_primitive_copy_bytes(i64 %destination, i64 %source, i64 %length) {
  %dst = inttoptr i64 %destination to ptr
  %src = inttoptr i64 %source to ptr
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %src, i64 %length, i1 false)
  ret void
}

define internal void @__vita_raw_primitive_allocation_failure() noreturn {
  call void @__vita_fail(ptr @.vita.allocation_failure, i64 24)
  unreachable
}

define internal i64 @__vita_raw_parse_float(i64 %address, i64 %kind, i64 %output) {
entry:
  %end = alloca ptr
  %text = inttoptr i64 %address to ptr
  switch i64 %kind, label %quad [i64 2, label %single
                                i64 3, label %double]
single:
  %single.value = call float @strtof(ptr %text, ptr %end)
  %single.bits = bitcast float %single.value to i32
  %single.wide = zext i32 %single.bits to i128
  br label %done
double:
  %double.value = call double @strtod(ptr %text, ptr %end)
  %double.bits = bitcast double %double.value to i64
  %double.wide = zext i64 %double.bits to i128
  br label %done
quad:
  %quad.value = call fp128 @strtof128(ptr %text, ptr %end)
  %quad.bits = bitcast fp128 %quad.value to i128
  br label %done
done:
  %bits = phi i128 [%single.wide, %single], [%double.wide, %double], [%quad.bits, %quad]
  call void @__vita_raw_store_wide(i64 %output, i128 %bits)
  %ptr = load ptr, ptr %end
  %suffix = ptrtoint ptr %ptr to i64
  ret i64 %suffix
}

define internal i64 @__vita_raw_format_float(i64 %address, i128 %bits, i64 %kind) {
entry:
  %out = inttoptr i64 %address to ptr
  switch i64 %kind, label %quad [i64 2, label %single
                                i64 3, label %double]
single:
  %single.bits = trunc i128 %bits to i32
  %single.value = bitcast i32 %single.bits to float
  %single.promoted = fpext float %single.value to double
  %single.size = call i32 (ptr, i64, ptr, ...) @snprintf(ptr %out, i64 64, ptr @.vita.primitive.f32, double %single.promoted)
  br label %done
double:
  %double.bits = trunc i128 %bits to i64
  %double.value = bitcast i64 %double.bits to double
  %double.size = call i32 (ptr, i64, ptr, ...) @snprintf(ptr %out, i64 64, ptr @.vita.primitive.f64, double %double.value)
  br label %done
quad:
  %quad.value = bitcast i128 %bits to fp128
  %quad.size = call i32 @strfromf128(ptr %out, i64 64, ptr @.vita.primitive.f128, fp128 %quad.value)
  br label %done
done:
  %size = phi i32 [%single.size, %single], [%double.size, %double], [%quad.size, %quad]
  %wide = zext i32 %size to i64
  ret i64 %wide
}

; The typed formatter sums the generic per-piece bounds in i128 before
; narrowing. The managed allocation still goes through the bootstrap runtime.
define internal i64 @__vita_format_allocate(i128 %capacity) {
entry:
  %valid = icmp ult i128 %capacity, 9223372036854775808
  br i1 %valid, label %allocate, label %fail
fail:
  call void @__vita_raw_primitive_allocation_failure()
  unreachable
allocate:
  %size = trunc i128 %capacity to i64
  %output = call i64 @__vita_rt_primitives_new_text(i64 %size)
  ret i64 %output
}

; At most 20 bytes are needed, including the sign for a signed input.
; Working with the unsigned magnitude handles both i64::MIN and u64::MAX.
define internal i64 @__vita_format_integer64(i64 %output, i64 %value, i1 %signed) {
entry:
  %buffer = alloca [20 x i8]
  %below_zero = icmp slt i64 %value, 0
  %negative = and i1 %signed, %below_zero
  %flipped = sub i64 0, %value
  %magnitude = select i1 %negative, i64 %flipped, i64 %value
  br label %digit
digit:
  %position = phi i64 [20, %entry], [%next, %digit]
  %rest = phi i64 [%magnitude, %entry], [%quotient, %digit]
  %next = sub i64 %position, 1
  %quotient = udiv i64 %rest, 10
  %remainder = urem i64 %rest, 10
  %narrow = trunc i64 %remainder to i8
  %character = add i8 %narrow, 48
  %slot = getelementptr inbounds [20 x i8], ptr %buffer, i64 0, i64 %next
  store i8 %character, ptr %slot
  %more = icmp ne i64 %quotient, 0
  br i1 %more, label %digit, label %sign
sign:
  br i1 %negative, label %minus, label %copy
minus:
  %minus.position = sub i64 %next, 1
  %minus.slot = getelementptr inbounds [20 x i8], ptr %buffer, i64 0, i64 %minus.position
  store i8 45, ptr %minus.slot
  br label %copy
copy:
  %start = phi i64 [%next, %sign], [%minus.position, %minus]
  %first = getelementptr inbounds [20 x i8], ptr %buffer, i64 0, i64 %start
  %length = sub i64 20, %start
  %destination = inttoptr i64 %output to ptr
  call void @llvm.memcpy.p0.p0.i64(ptr %destination, ptr %first, i64 %length, i1 false)
  ret i64 %length
}
