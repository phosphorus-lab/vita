define hidden zeroext i1 @__vita_bytes_normalize_interpreter(ptr %input, i64 %length, ptr %destination) {
  %source = ptrtoint ptr %input to i64
  %output = ptrtoint ptr %destination to i64
  %valid = call i1 @__vita_rt_bytes_normalize_hex(i64 %source, i64 %length, i64 %output)
  ret i1 %valid
}
