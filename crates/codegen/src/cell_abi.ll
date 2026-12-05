%vita.cell = type { i64, [2 x i64], i1 }

define internal void @__vita_raw_release_text(i128 %value) {
  call void @__vita_text_release(i128 %value)
  ret void
}

define internal ptr @__vita_cell_new(i128 %value, i1 %text) {
  %out = call i64 @__vita_rt_memory_cell_new(i128 %value, i1 %text)
  %ptr = inttoptr i64 %out to ptr
  ret ptr %ptr
}

define internal void @__vita_cell_retain(ptr %cell) {
  %address = ptrtoint ptr %cell to i64
  call void @__vita_rt_memory_cell_retain(i64 %address)
  ret void
}

define internal void @__vita_cell_release(ptr %cell) {
  %address = ptrtoint ptr %cell to i64
  call void @__vita_rt_memory_cell_release(i64 %address)
  ret void
}

define internal void @__vita_cell_write(ptr %cell, i128 %value) {
  %address = ptrtoint ptr %cell to i64
  call void @__vita_rt_memory_cell_write(i64 %address, i128 %value)
  ret void
}

define internal ptr @__vita_cell_update(ptr %cell, i1 %shared, i128 %value) {
  %address = ptrtoint ptr %cell to i64
  %out = call i64 @__vita_rt_memory_cell_update(i64 %address, i1 %shared, i128 %value)
  %ptr = inttoptr i64 %out to ptr
  ret ptr %ptr
}

define internal ptr @__vita_cell_update_path(ptr %cell, i128 %value) {
  %address = ptrtoint ptr %cell to i64
  %out = call i64 @__vita_rt_memory_cell_update_path(i64 %address, i128 %value)
  %ptr = inttoptr i64 %out to ptr
  ret ptr %ptr
}

define internal void @__vita_cell_drop_value(ptr %cell) {
  %address = ptrtoint ptr %cell to i64
  call void @__vita_rt_memory_cell_drop_value(i64 %address)
  ret void
}
