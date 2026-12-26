declare fp128 @strtof128(ptr, ptr)
@.vita.primitive.f128 = private constant [6 x i8] c"%.35e\00"

define internal i128 @__vita_raw_parse_quad(ptr %text, ptr %end) {
  %value = call fp128 @strtof128(ptr %text, ptr %end)
  %bits = bitcast fp128 %value to i128
  ret i128 %bits
}

define internal i32 @__vita_raw_format_quad(ptr %out, i128 %bits) {
  %value = bitcast i128 %bits to fp128
  %size = call i32 @strfromf128(ptr %out, i64 64, ptr @.vita.primitive.f128, fp128 %value)
  ret i32 %size
}
