
; malloc supplies the natural alignment of every supported C element type.
; Keep the pointer nonnull for the zero-length case as well.
define internal ptr @__vita_buffer_alloc(i64 %bytes, i1 %fits) {
entry:
  br i1 %fits, label %allocate, label %failure
allocate:
  %empty = icmp eq i64 %bytes, 0
  %size = select i1 %empty, i64 1, i64 %bytes
  %memory = call ptr @malloc(i64 %size)
  %valid = icmp ne ptr %memory, null
  br i1 %valid, label %done, label %failure
failure:
  call void @__vita_fail(ptr @.vita.allocation_failure, i64 24)
  unreachable
done:
  ret ptr %memory
}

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
  br i1 %pristine, label %direct, label %fallback
direct:
  %data.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 1
  %data = load ptr, ptr %data.slot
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
