; A pristine packed leaf is a single contiguous view into one immutable
; literal. Cached cells may have been written by shared aliases.
define internal ptr @__vita_buffer_packed_read(ptr %map) {
entry:
  %length = call i64 @__vita_array_length(ptr %map)
  %empty = icmp eq i64 %length, 0
  br i1 %empty, label %fallback, label %root
root:
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %node = load ptr, ptr %root.slot
  %left.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  %leaf = icmp eq ptr %left, null
  br i1 %leaf, label %classify, label %fallback
classify:
  %backing = call ptr @__vita_node_right(ptr %node)
  %packed = icmp ne ptr %backing, null
  br i1 %packed, label %check, label %fallback
check:
  %override.slot = call ptr @__vita_packed_override_slot(ptr %node)
  %overrides = load ptr, ptr %override.slot
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  %no.overrides = icmp eq ptr %overrides, null
  %no.cache = icmp eq ptr %cache, null
  %pristine = and i1 %no.overrides, %no.cache
  %data.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 1
  %data = load ptr, ptr %data.slot
  %address = ptrtoint ptr %data to i64
  %tag = and i64 %address, 1
  %stride.four = icmp eq i64 %tag, 0
  %matches = and i1 %pristine, %stride.four
  br i1 %matches, label %direct, label %fallback
direct:
  %offset = call i64 @__vita_packed_offset(ptr %node, i64 0)
  %start = getelementptr inbounds i32, ptr %data, i64 %offset
  ret ptr %start
fallback:
  ret ptr null
}

define internal i128 @__vita_buffer_read_cell(ptr %map, i64 %index) {
entry:
  %slot = call ptr @__vita_array_at(ptr %map, i64 %index)
  %cell = load ptr, ptr %slot
  %data = getelementptr inbounds %vita.cell, ptr %cell, i32 0, i32 1
  %value = load i128, ptr %data, align 8
  ret i128 %value
}

define internal ptr @__vita_buffer_commit(ptr %map, i1 %shared, i64 %index, i128 %value) {
entry:
  br i1 %shared, label %write.shared, label %write.ordinary
write.shared:
  %shared.slot = call ptr @__vita_array_at(ptr %map, i64 %index)
  %shared.cell = load ptr, ptr %shared.slot
  call void @__vita_cell_write(ptr %shared.cell, i128 %value)
  ret ptr %map
write.ordinary:
  %unique = call ptr @__vita_map_unique(ptr %map)
  %slot = call ptr @__vita_map_unique_at(ptr %unique, i64 %index)
  %cell = load ptr, ptr %slot
  %updated = call ptr @__vita_cell_update_path(ptr %cell, i128 %value)
  store ptr %updated, ptr %slot
  ret ptr %unique
}

define internal i64 @__vita_raw_array_length(i64 %address) {
  %array = inttoptr i64 %address to ptr
  %length = call i64 @__vita_array_length(ptr %array)
  ret i64 %length
}

define internal i64 @__vita_raw_packed_read(i64 %address) {
  %array = inttoptr i64 %address to ptr
  %buffer = call ptr @__vita_buffer_packed_read(ptr %array)
  %value = ptrtoint ptr %buffer to i64
  ret i64 %value
}

define internal i128 @__vita_raw_array_value(i64 %address, i64 %index, i64 %width) {
  %array = inttoptr i64 %address to ptr
  %packed = icmp eq i64 %width, 4
  br i1 %packed, label %narrow, label %check.width
narrow:
  %v = call i32 @__vita_array_read_i32(ptr %array, i64 %index)
  %extended = zext i32 %v to i128
  ret i128 %extended
check.width:
  %width.eight = icmp eq i64 %width, 8
  br i1 %width.eight, label %word, label %wide
word:
  %word.bits = call i64 @__vita_array_read_i64(ptr %array, i64 %index)
  %word.extended = zext i64 %word.bits to i128
  ret i128 %word.extended
wide:
  %full = call i128 @__vita_buffer_read_cell(ptr %array, i64 %index)
  ret i128 %full
}

define internal i64 @__vita_raw_commit(i64 %address, i1 %shared, i64 %index, i128 %value) {
  %array = inttoptr i64 %address to ptr
  %updated = call ptr @__vita_buffer_commit(ptr %array, i1 %shared, i64 %index, i128 %value)
  %out = ptrtoint ptr %updated to i64
  ret i64 %out
}
