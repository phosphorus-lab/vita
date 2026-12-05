define internal i64 @__vita_raw_hex_load_byte(i64 %address) {
  %pointer = inttoptr i64 %address to ptr
  %byte = load i8, ptr %pointer, align 1
  %value = zext i8 %byte to i64
  ret i64 %value
}

define internal void @__vita_raw_hex_store_byte(i64 %address, i64 %value) {
  %pointer = inttoptr i64 %address to ptr
  %byte = trunc i64 %value to i8
  store i8 %byte, ptr %pointer, align 1
  ret void
}
