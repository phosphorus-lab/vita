; getline-compatible byte reader for UCRT. The caller provides a null
; buffer/zero capacity, owns the allocation, and handles UTF-8 and CRLF.
define internal i64 @getline(ptr %buffer.slot, ptr %capacity.slot, ptr %stream) {
entry:
  br label %read
read:
  %count = phi i64 [0, %entry], [%next.count, %append]
  %byte = call i32 @fgetc(ptr %stream)
  %eof = icmp slt i32 %byte, 0
  br i1 %eof, label %finish, label %reserve
reserve:
  %capacity = load i64, ptr %capacity.slot
  %needed = add i64 %count, 2
  %fits = icmp uge i64 %capacity, %needed
  br i1 %fits, label %append, label %grow
grow:
  %huge = icmp uge i64 %capacity, 4611686018427387904
  br i1 %huge, label %failed, label %allocate
allocate:
  %old = load ptr, ptr %buffer.slot
  %empty = icmp eq i64 %capacity, 0
  %doubled = shl i64 %capacity, 1
  %size = select i1 %empty, i64 128, i64 %doubled
  %new = call ptr @realloc(ptr %old, i64 %size)
  %missing = icmp eq ptr %new, null
  br i1 %missing, label %failed, label %updated
updated:
  store ptr %new, ptr %buffer.slot
  store i64 %size, ptr %capacity.slot
  br label %append
append:
  %buffer = load ptr, ptr %buffer.slot
  %address = getelementptr i8, ptr %buffer, i64 %count
  %small = trunc i32 %byte to i8
  store i8 %small, ptr %address
  %next.count = add i64 %count, 1
  %lf = icmp eq i32 %byte, 10
  br i1 %lf, label %line, label %read
line:
  %terminator = getelementptr i8, ptr %buffer, i64 %next.count
  store i8 0, ptr %terminator
  ret i64 %next.count
finish:
  %nonempty = icmp ne i64 %count, 0
  br i1 %nonempty, label %partial, label %failed
partial:
  %last.buffer = load ptr, ptr %buffer.slot
  %last.terminator = getelementptr i8, ptr %last.buffer, i64 %count
  store i8 0, ptr %last.terminator
  ret i64 %count
failed:
  ret i64 -1
}
