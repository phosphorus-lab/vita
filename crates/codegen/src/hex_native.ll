@.vita.hex.invalid = private constant [1 x i8] c"-"

define internal i128 @__vita_bytes_normalize(i64 %source, i64 %length) {
entry:
  %pointer = inttoptr i64 %source to ptr
  %output = call i128 @__vita_text_copy(ptr %pointer, i64 %length)
  %target = trunc i128 %output to i64
  %valid = call i1 @__vita_rt_bytes_normalize_hex(i64 %source, i64 %length, i64 %target)
  br i1 %valid, label %return, label %invalid
return:
  ret i128 %output
invalid:
  call void @__vita_text_release(i128 %output)
  %marker = ptrtoint ptr @.vita.hex.invalid to i128
  %descriptor = or i128 %marker, 18446744073709551616
  ret i128 %descriptor
}
