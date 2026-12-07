; Only functions on a call cycle need the check. Cache the glibc stack boundary
; per thread, leaving room for callees, destructors and the failure diagnostic.
; The initial maximum forces the first call onto the cold initialization path.
@.vita.stack_limit = internal thread_local global i64 -1
declare ptr @llvm.stacksave.p0()

define internal void @__vita_check_stack(ptr %message, i64 %length) alwaysinline {
entry:
  %boundary = load i64, ptr @.vita.stack_limit
  %stack = call ptr @llvm.stacksave.p0()
  %pointer = ptrtoint ptr %stack to i64
  %valid = icmp uge i64 %pointer, %boundary
  br i1 %valid, label %ok, label %cold, !prof !{!"branch_weights", i32 10000, i32 1}
cold:
  call void @__vita_stack_slow(i64 %pointer, i64 %boundary, ptr %message, i64 %length)
  br label %ok
ok:
  ret void
}

define internal void @__vita_stack_slow(i64 %stack, i64 %boundary, ptr %message, i64 %length) cold noinline {
entry:
  %untouched = icmp eq i64 %boundary, -1
  br i1 %untouched, label %initialize, label %fail
initialize:
  %base = call i64 @vita_stack_base()
  %reserve = add i64 %base, 262144
  %known = icmp ne i64 %base, 0
  %limit = select i1 %known, i64 %reserve, i64 1
  store i64 %limit, ptr @.vita.stack_limit
  %valid = icmp uge i64 %stack, %limit
  br i1 %valid, label %ok, label %fail
fail:
  call void @__vita_fail(ptr %message, i64 %length)
  unreachable
ok:
  ret void
}
