; The reference interpreter owns the logical cell map and applies the returned
; changes. Its callbacks expose only scalar bits for the duration of this call.
declare i64 @__vita_interp_buffer_length(i64)
declare i128 @__vita_interp_buffer_value(i64, i64)
declare void @__vita_interp_buffer_change(i64, i64, i128)

define internal i64 @__vita_raw_array_length(i64 %ctx) {
  %n = call i64 @__vita_interp_buffer_length(i64 %ctx)
  ret i64 %n
}
define internal i64 @__vita_raw_packed_read(i64 %ctx) {
  ret i64 0
}
define internal i128 @__vita_raw_array_value(i64 %ctx, i64 %index, i64 %width) {
  %n = call i128 @__vita_interp_buffer_value(i64 %ctx, i64 %index)
  ret i128 %n
}
define internal i64 @__vita_raw_commit(i64 %ctx, i1 %shared, i64 %index, i128 %value) {
  call void @__vita_interp_buffer_change(i64 %ctx, i64 %index, i128 %value)
  ret i64 %ctx
}
define hidden void @__vita_interp_call_buffer(ptr %callback, ptr %context, i64 %width, i32 %writable) {
  %fn = ptrtoint ptr %callback to i64
  %ctx = ptrtoint ptr %context to i64
  %write = icmp ne i32 %writable, 0
  call i64 @__vita_rt_ffi_call_buffer(i64 %fn, i64 %ctx, i1 false, i64 %width, i1 %write)
  ret void
}
