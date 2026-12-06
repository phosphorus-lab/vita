define internal ptr @__vita_storage_copy_cell(ptr %source) {
entry:
  %data = getelementptr inbounds %vita.cell, ptr %source, i32 0, i32 1
  %value = load i128, ptr %data, align 8
  %flag = getelementptr inbounds %vita.cell, ptr %source, i32 0, i32 2
  %text = load i1, ptr %flag
  br i1 %text, label %retain, label %copy
retain:
  call void @__vita_text_retain(i128 %value)
  br label %copy
copy:
  %result = call ptr @__vita_cell_new(i128 %value, i1 %text)
  ret ptr %result
}

define internal ptr @__vita_storage_copy_map(ptr %source) {
entry:
  %length = call i64 @__vita_array_length(ptr %source)
  %empty = icmp eq i64 %length, 0
  br i1 %empty, label %read.rank, label %copy
read.rank:
  %rank.slot = getelementptr inbounds %vita.empty.map, ptr %source, i32 0, i32 1
  %trailing.rank = load i64, ptr %rank.slot
  br label %copy
copy:
  %rank = phi i64 [ 0, %entry ], [ %trailing.rank, %read.rank ]
  %result = call ptr @__vita_array_slice(ptr %source, i64 0, i64 %length, i64 %rank)
  %inline.enums = load i1, ptr @.vita.inline_enum_headers
  br i1 %inline.enums, label %copy.header, label %done
copy.header:
  %header = call i64 @__vita_map_header(ptr %source)
  call void @__vita_map_set_header(ptr %result, i64 %header)
  br label %done
done:
  ret ptr %result
}

; One memo entry per original cell. A separate link queues aggregate copies
; for filling without recursing on the guest data.
%vita.clone.memo = type { ptr, ptr, ptr, ptr }

define internal ptr @__vita_clone_once(ptr %source, i1 %nested, ptr %memo, ptr %pending) {
entry:
  %head = load ptr, ptr %memo
  br label %search
search:
  %item = phi ptr [ %head, %entry ], [ %next, %advance ]
  %missing = icmp eq ptr %item, null
  br i1 %missing, label %create, label %compare
compare:
  %original = load ptr, ptr %item
  %same = icmp eq ptr %original, %source
  br i1 %same, label %found, label %advance
found:
  %found.slot = getelementptr inbounds %vita.clone.memo, ptr %item, i32 0, i32 1
  %existing = load ptr, ptr %found.slot
  call void @__vita_cell_retain(ptr %existing)
  ret ptr %existing
advance:
  %next.slot = getelementptr inbounds %vita.clone.memo, ptr %item, i32 0, i32 2
  %next = load ptr, ptr %next.slot
  br label %search
create:
  br i1 %nested, label %make.map, label %make.cell
make.cell:
  %cell = call ptr @__vita_storage_copy_cell(ptr %source)
  br label %remember
make.map:
  %length = call i64 @__vita_array_length(ptr %source)
  %empty = icmp eq i64 %length, 0
  br i1 %empty, label %make.empty, label %make.branch
make.empty:
  %empty.map = call ptr @__vita_storage_copy_map(ptr %source)
  br label %remember
make.branch:
  %map = call ptr @__vita_array_new(i64 %length)
  %inline.enums = load i1, ptr @.vita.inline_enum_headers
  br i1 %inline.enums, label %copy.header, label %remember
copy.header:
  %header = call i64 @__vita_map_header(ptr %source)
  call void @__vita_map_set_header(ptr %map, i64 %header)
  br label %remember
remember:
  %copy = phi ptr [ %cell, %make.cell ], [ %empty.map, %make.empty ], [ %map, %make.branch ], [ %map, %copy.header ]
  %needs.fill = phi i1 [ false, %make.cell ], [ false, %make.empty ], [ true, %make.branch ], [ true, %copy.header ]
  %new = call ptr @__vita_map_alloc(i64 32)
  %copy.slot = getelementptr inbounds %vita.clone.memo, ptr %new, i32 0, i32 1
  %link.slot = getelementptr inbounds %vita.clone.memo, ptr %new, i32 0, i32 2
  store ptr %source, ptr %new
  store ptr %copy, ptr %copy.slot
  store ptr %head, ptr %link.slot
  store ptr %new, ptr %memo
  br i1 %needs.fill, label %enqueue, label %done
enqueue:
  %work = load ptr, ptr %pending
  %work.slot = getelementptr inbounds %vita.clone.memo, ptr %new, i32 0, i32 3
  store ptr %work, ptr %work.slot
  store ptr %new, ptr %pending
  br label %done
done:
  ret ptr %copy
}

define internal ptr @__vita_storage_clone_map(ptr %source) {
entry:
  %memo = alloca ptr
  %pending = alloca ptr
  store ptr null, ptr %memo
  store ptr null, ptr %pending
  %result = call ptr @__vita_clone_once(ptr %source, i1 true, ptr %memo, ptr %pending)
  br label %dispatch
dispatch:
  %work = load ptr, ptr %pending
  %no.work = icmp eq ptr %work, null
  br i1 %no.work, label %cleanup, label %start
start:
  %work.slot = getelementptr inbounds %vita.clone.memo, ptr %work, i32 0, i32 3
  %next.work = load ptr, ptr %work.slot
  store ptr %next.work, ptr %pending
  %original = load ptr, ptr %work
  %copy.slot = getelementptr inbounds %vita.clone.memo, ptr %work, i32 0, i32 1
  %copy = load ptr, ptr %copy.slot
  %length = call i64 @__vita_array_length(ptr %original)
  br label %fill
fill:
  %index = phi i64 [ 0, %start ], [ %following, %store.element ]
  %finished = icmp eq i64 %index, %length
  br i1 %finished, label %dispatch, label %element
element:
  %from = call ptr @__vita_array_at(ptr %original, i64 %index)
  %item = load { ptr, i1 }, ptr %from
  %child = extractvalue { ptr, i1 } %item, 0
  %nested = extractvalue { ptr, i1 } %item, 1
  %inline.enums = load i1, ptr @.vita.inline_enum_headers
  %empty = icmp eq ptr %child, null
  %inline.tag = and i1 %inline.enums, %empty
  br i1 %inline.tag, label %store.element, label %clone.child
clone.child:
  %child.copy = call ptr @__vita_clone_once(ptr %child, i1 %nested, ptr %memo, ptr %pending)
  br label %store.element
store.element:
  %stored.child = phi ptr [ null, %element ], [ %child.copy, %clone.child ]
  %value = insertvalue { ptr, i1 } %item, ptr %stored.child, 0
  %to = call ptr @__vita_array_at(ptr %copy, i64 %index)
  store { ptr, i1 } %value, ptr %to
  %following = add i64 %index, 1
  br label %fill
cleanup:
  %first = load ptr, ptr %memo
  br label %free.entry
free.entry:
  %memo.entry = phi ptr [ %first, %cleanup ], [ %next.entry, %free.current ]
  %finished.cleanup = icmp eq ptr %memo.entry, null
  br i1 %finished.cleanup, label %done, label %free.current
free.current:
  %link = getelementptr inbounds %vita.clone.memo, ptr %memo.entry, i32 0, i32 2
  %next.entry = load ptr, ptr %link
  call void @free(ptr %memo.entry)
  br label %free.entry
done:
  ret ptr %result
}
