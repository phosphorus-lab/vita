; A packed str is its data pointer in the low word and byte length in the high
; word. Bit 127 identifies a heap buffer preceded by an owning reference count.
declare ptr @malloc(i64)
declare void @free(ptr)
declare void @llvm.memcpy.p0.p0.i64(ptr, ptr, i64, i1)

@.vita.allocation_failure = private unnamed_addr constant [24 x i8] c"vita: allocation failed\0A"

define internal i128 @__vita_text_copy(ptr %source, i64 %length) {
entry:
  %size = add i64 %length, 8
  %header = call ptr @malloc(i64 %size)
  %valid = icmp ne ptr %header, null
  br i1 %valid, label %initialize, label %failure
failure:
  call void @__vita_fail(ptr @.vita.allocation_failure, i64 24)
  unreachable
initialize:
  store i64 1, ptr %header
  %data = getelementptr inbounds i8, ptr %header, i64 8
  call void @llvm.memcpy.p0.p0.i64(ptr %data, ptr %source, i64 %length, i1 false)
  %pointer = ptrtoint ptr %data to i128
  %length.wide = zext i64 %length to i128
  %descriptor = shl i128 %length.wide, 64
  %unflagged = or i128 %descriptor, %pointer
  %value = or i128 %unflagged, -170141183460469231731687303715884105728
  ret i128 %value
}

define internal void @__vita_text_retain(i128 %value) {
entry:
  %owned = icmp slt i128 %value, 0
  br i1 %owned, label %retain, label %done
retain:
  %data = inttoptr i128 %value to ptr
  %header = getelementptr inbounds i8, ptr %data, i64 -8
  %previous = load i64, ptr %header
  %next = add i64 %previous, 1
  store i64 %next, ptr %header
  br label %done
done:
  ret void
}

define internal void @__vita_text_release(i128 %value) {
entry:
  %owned = icmp slt i128 %value, 0
  br i1 %owned, label %release, label %done
release:
  %data = inttoptr i128 %value to ptr
  %header = getelementptr inbounds i8, ptr %data, i64 -8
  %previous = load i64, ptr %header
  %last = icmp eq i64 %previous, 1
  br i1 %last, label %destroy, label %decrement
destroy:
  call void @free(ptr %header)
  br label %done
decrement:
  %next = sub i64 %previous, 1
  store i64 %next, ptr %header
  br label %done
done:
  ret void
}
