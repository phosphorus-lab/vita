declare i64 @pthread_self()
declare i32 @pthread_getattr_np(i64, ptr)
declare i32 @pthread_attr_getstack(ptr, ptr, ptr)
declare i32 @pthread_attr_destroy(ptr)

define internal i64 @__vita_raw_current_thread() {
  %id = call i64 @pthread_self()
  ret i64 %id
}
define internal i32 @__vita_raw_thread_attributes(i64 %id, i64 %attr) {
  %a = inttoptr i64 %attr to ptr
  %status = call i32 @pthread_getattr_np(i64 %id, ptr %a)
  ret i32 %status
}
define internal i32 @__vita_raw_attribute_stack(i64 %attr, i64 %base, i64 %size) {
  %a = inttoptr i64 %attr to ptr
  %b = inttoptr i64 %base to ptr
  %s = inttoptr i64 %size to ptr
  %status = call i32 @pthread_attr_getstack(ptr %a, ptr %b, ptr %s)
  ret i32 %status
}
define internal void @__vita_raw_destroy_attributes(i64 %attr) {
  %a = inttoptr i64 %attr to ptr
  call i32 @pthread_attr_destroy(ptr %a)
  ret void
}
define internal i64 @__vita_raw_load_word(i64 %addr) {
  %a = inttoptr i64 %addr to ptr
  %value = load i64, ptr %a
  ret i64 %value
}
define hidden i64 @vita_stack_base() {
  %attr = alloca [56 x i8], align 8
  %base = alloca ptr, align 8
  %size = alloca i64, align 8
  %a = ptrtoint ptr %attr to i64
  %b = ptrtoint ptr %base to i64
  %s = ptrtoint ptr %size to i64
  %result = call i64 @__vita_rt_stack_stack_base(i64 %a, i64 %b, i64 %s)
  ret i64 %result
}
