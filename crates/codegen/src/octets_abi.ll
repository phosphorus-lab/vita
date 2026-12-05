declare void @llvm.memset.p0.i64(ptr, i8, i64, i1)

@.vita.octets.empty_text = private unnamed_addr constant [1 x i8] zeroinitializer

define internal i128 @__vita_octets_to_hex(i64 %address, i64 %length) {
  %empty = icmp eq i64 %length, 0
  br i1 %empty, label %return.empty, label %encode
return.empty:
  ret i128 ptrtoint (ptr @.vita.octets.empty_text to i128)
encode:
  %text = call i128 @__vita_rt_octets_to_hex(i64 %address, i64 %length)
  ret i128 %text
}

; Reserve the top descriptor bit for ownership and room for the refcount.
define internal i64 @__vita_raw_octets_allocate(i64 %length) {
entry:
  %fits = icmp ule i64 %length, 9223372036854775799
  br i1 %fits, label %allocate, label %fail
allocate:
  %size = add i64 %length, 8
  %address = call i64 @__vita_raw_allocate(i64 %size)
  ret i64 %address
fail:
  call void @__vita_fail(ptr @.vita.allocation_failure, i64 24)
  unreachable
}

define internal i64 @__vita_raw_octets_load(i64 %address) {
  %pointer = inttoptr i64 %address to ptr
  %byte = load i8, ptr %pointer, align 1
  %value = zext i8 %byte to i64
  ret i64 %value
}

define internal void @__vita_raw_octets_store(i64 %address, i64 %value) {
  %pointer = inttoptr i64 %address to ptr
  %byte = trunc i64 %value to i8
  store i8 %byte, ptr %pointer, align 1
  ret void
}

define internal void @__vita_raw_octets_zero_fill(i64 %address, i64 %length) {
  %pointer = inttoptr i64 %address to ptr
  call void @llvm.memset.p0.i64(ptr %pointer, i8 0, i64 %length, i1 false)
  ret void
}

define internal void @__vita_raw_octets_release(i128 %bytes) {
  call void @__vita_text_release(i128 %bytes)
  ret void
}

define internal i1 @__vita_raw_octets_valid_utf8(i64 %address, i64 %length) {
  %pointer = inttoptr i64 %address to ptr
  %valid = call i1 @__vita_valid_utf8(ptr %pointer, i64 %length)
  ret i1 %valid
}

define internal i128 @__vita_octets_to_text(i128 %bytes, i64 %address, i64 %length) {
entry:
  %empty = icmp eq i64 %length, 0
  br i1 %empty, label %return.empty, label %validate
validate:
  %valid = call i1 @__vita_raw_octets_valid_utf8(i64 %address, i64 %length)
  br i1 %valid, label %share, label %return.empty
share:
  call void @__vita_text_retain(i128 %bytes)
  ret i128 %bytes
return.empty:
  ret i128 ptrtoint (ptr @.vita.octets.empty_text to i128)
}
