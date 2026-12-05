define internal ptr @__vita_scalar_result(i128 %tag, i128 %payload, i1 %has.text) {
entry:
  %map = call ptr @__vita_array_new(i64 2)
  %tag.cell = call ptr @__vita_cell_new(i128 %tag, i1 false)
  %tag.slot = call ptr @__vita_array_at(ptr %map, i64 0)
  %tag.entry = insertvalue { ptr, i1 } zeroinitializer, ptr %tag.cell, 0
  store { ptr, i1 } %tag.entry, ptr %tag.slot
  %payload.cell = call ptr @__vita_cell_new(i128 %payload, i1 %has.text)
  %payload.slot = call ptr @__vita_array_at(ptr %map, i64 1)
  %payload.entry = insertvalue { ptr, i1 } zeroinitializer, ptr %payload.cell, 0
  store { ptr, i1 } %payload.entry, ptr %payload.slot
  ret ptr %map
}

