define internal void @__vita_raw_invoke(i64 %fn, i64 %address, i64 %count) {
  %callback = inttoptr i64 %fn to ptr
  %buffer = inttoptr i64 %address to ptr
  call void %callback(ptr %buffer, i64 %count)
  ret void
}

define internal void @__vita_raw_allocation_failed() {
  call void @__vita_fail(ptr @.vita.allocation_failure, i64 24)
  unreachable
}

define internal i128 @__vita_raw_load_element(i64 %address, i64 %width) {
  %tmp = alloca i128, align 16
  store i128 0, ptr %tmp
  %src = inttoptr i64 %address to ptr
  call void @llvm.memcpy.p0.p0.i64(ptr %tmp, ptr %src, i64 %width, i1 false)
  %value = load i128, ptr %tmp
  ret i128 %value
}

define internal void @__vita_raw_store_element(i64 %address, i64 %width, i128 %value) {
  %tmp = alloca i128, align 16
  store i128 %value, ptr %tmp
  %dst = inttoptr i64 %address to ptr
  call void @llvm.memcpy.p0.p0.i64(ptr %dst, ptr %tmp, i64 %width, i1 false)
  ret void
}
