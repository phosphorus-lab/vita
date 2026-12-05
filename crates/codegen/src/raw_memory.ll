define internal i64 @__vita_raw_allocate(i64 %size) {
  %ptr = call ptr @malloc(i64 %size)
  %valid = icmp ne ptr %ptr, null
  br i1 %valid, label %done, label %fail
fail:
  call void @__vita_fail(ptr @.vita.allocation_failure, i64 24)
  unreachable
done:
  %address = ptrtoint ptr %ptr to i64
  ret i64 %address
}

define internal void @__vita_raw_deallocate(i64 %address) {
  %ptr = inttoptr i64 %address to ptr
  call void @free(ptr %ptr)
  ret void
}

define internal i64 @__vita_raw_load_word(i64 %address) {
  %ptr = inttoptr i64 %address to ptr
  %value = load i64, ptr %ptr, align 8
  ret i64 %value
}

define internal void @__vita_raw_store_word(i64 %address, i64 %value) {
  %ptr = inttoptr i64 %address to ptr
  store i64 %value, ptr %ptr, align 8
  ret void
}

define internal i128 @__vita_raw_load_wide(i64 %address) {
  %ptr = inttoptr i64 %address to ptr
  %value = load i128, ptr %ptr, align 8
  ret i128 %value
}

define internal void @__vita_raw_store_wide(i64 %address, i128 %value) {
  %ptr = inttoptr i64 %address to ptr
  store i128 %value, ptr %ptr, align 8
  ret void
}

define internal i1 @__vita_raw_load_flag(i64 %address) {
  %ptr = inttoptr i64 %address to ptr
  %value = load i1, ptr %ptr, align 1
  ret i1 %value
}

define internal void @__vita_raw_store_flag(i64 %address, i1 %value) {
  %ptr = inttoptr i64 %address to ptr
  store i1 %value, ptr %ptr, align 1
  ret void
}

define internal void @__vita_raw_copy_bytes(i64 %to, i64 %from, i64 %size) {
  %dst = inttoptr i64 %to to ptr
  %src = inttoptr i64 %from to ptr
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %src, i64 %size, i1 false)
  ret void
}
