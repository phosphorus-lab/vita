; A packed str is its data pointer in the low word and byte length in the high
; word. Bit 127 identifies a heap buffer preceded by an owning reference count.
declare ptr @malloc(i64)
declare void @free(ptr)
declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)

@.vita.allocation_failure = private unnamed_addr constant [24 x i8] c"vita: allocation failed\0A"

define internal i64 @__vita_raw_text_address(i128 %value) {
  %address = trunc i128 %value to i64
  ret i64 %address
}
define internal i128 @__vita_raw_make_text(i64 %address, i64 %length) {
  %low = zext i64 %address to i128
  %wide = zext i64 %length to i128
  %shift = shl i128 %wide, 64
  %bits = or i128 %shift, %low
  %owned = or i128 %bits, -170141183460469231731687303715884105728
  ret i128 %owned
}
define internal i128 @__vita_text_copy(ptr %source, i64 %length) {
  %address = ptrtoint ptr %source to i64
  %text = call i128 @__vita_rt_text_copy(i64 %address, i64 %length)
  ret i128 %text
}

; The original descriptor is still live, and the caller checked the range.
define internal i128 @__vita_text_slice_owned(i128 %original, ptr %data, i64 %count, i64 %length) {
  %owned = icmp slt i128 %original, 0
  %whole = icmp eq i64 %count, %length
  %reuse = and i1 %owned, %whole
  br i1 %reuse, label %share, label %copy
share:
  call void @__vita_text_retain(i128 %original)
  ret i128 %original
copy:
  %result = call i128 @__vita_text_copy(ptr %data, i64 %count)
  ret i128 %result
}

define internal i128 @__vita_text_replacement(i128 %result, i128 %original, i64 %source, i64 %count) {
  %unchanged = icmp eq i128 %result, 0
  br i1 %unchanged, label %reuse, label %done
reuse:
  %data = inttoptr i64 %source to ptr
  %same = call i128 @__vita_text_slice_owned(i128 %original, ptr %data, i64 %count, i64 %count)
  ret i128 %same
done:
  ret i128 %result
}

; The callers establish index <= length before checking the UTF-8 boundary.
define internal i1 @__vita_text_boundary(ptr %text, i64 %length, i64 %index) {
entry:
  %end = icmp eq i64 %index, %length
  br i1 %end, label %accept, label %inspect
accept:
  ret i1 true
inspect:
  %ptr = getelementptr i8, ptr %text, i64 %index
  %byte = load i8, ptr %ptr
  %tag = and i8 %byte, -64
  %boundary = icmp ne i8 %tag, -128
  ret i1 %boundary
}

define internal void @__vita_text_retain(i128 %text) {
  call void @__vita_rt_text_retain(i128 %text)
  ret void
}

define internal void @__vita_text_release(i128 %text) {
  call void @__vita_rt_text_release(i128 %text)
  ret void
}

define internal i64 @__vita_raw_load_byte(i64 %address) {
  %ptr = inttoptr i64 %address to ptr
  %byte = load i8, ptr %ptr, align 1
  %word = zext i8 %byte to i64
  ret i64 %word
}

define internal i64 @__vita_raw_find_bytes(i64 %source, i64 %count, i64 %needle, i64 %size, i64 %from) {
  %index = call i64 @__vita_rt_text_find_bytes(i64 %source, i64 %count, i64 %needle, i64 %size, i64 %from)
  ret i64 %index
}
