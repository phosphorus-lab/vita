; Packed leaves use immutable stride-four or stride-eight bytes plus a sparse list for each side:
; the shared backing tracks identities that have been observed by reference;
; a particular view tracks positions it has independently rebound or detached.
%vita.packed_backing = type { i64, ptr, ptr }
%vita.packed_leaf = type { i64, i64, ptr, ptr, i64, ptr }
%vita.packed_entry = type { i64, ptr, { ptr, i1 } }

define internal ptr @__vita_packed_leaf_new(i64 %length, ptr %backing, i64 %start) {
entry:
  %leaf = call ptr @__vita_node_create(i64 %length, ptr null, ptr %backing, i64 16)
  %start.slot = getelementptr inbounds %vita.packed_leaf, ptr %leaf, i32 0, i32 4
  %overrides = getelementptr inbounds %vita.packed_leaf, ptr %leaf, i32 0, i32 5
  store i64 %start, ptr %start.slot
  store ptr null, ptr %overrides
  ret ptr %leaf
}

define internal ptr @__vita_packed_node_new(ptr %data, i64 %length, i1 %repeat, i64 %stride) {
entry:
  %small = icmp ule i64 %length, 32
  br i1 %small, label %leaf, label %branch
leaf:
  %backing = call ptr @__vita_map_alloc(i64 24)
  %data.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 1
  %cache = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  ; Older split units use the same 24-byte backing with an aligned data
  ; pointer and no tag. Only isolated units construct wide leaves.
  %wide = icmp eq i64 %stride, 8
  %tag = zext i1 %wide to i64
  %address = ptrtoint ptr %data to i64
  %tagged = or i64 %address, %tag
  %data.encoded = inttoptr i64 %tagged to ptr
  store ptr %data.encoded, ptr %data.slot
  store ptr null, ptr %cache
  %packed = call ptr @__vita_packed_leaf_new(i64 %length, ptr %backing, i64 0)
  ret ptr %packed
branch:
  %mid = lshr i64 %length, 1
  %rest = sub i64 %length, %mid
  %offset = select i1 %repeat, i64 0, i64 %mid
  %bytes = mul i64 %offset, %stride
  %right.data = getelementptr inbounds i8, ptr %data, i64 %bytes
  %left = call ptr @__vita_packed_node_new(ptr %data, i64 %mid, i1 %repeat, i64 %stride)
  %right = call ptr @__vita_packed_node_new(ptr %right.data, i64 %rest, i1 %repeat, i64 %stride)
  %node = call ptr @__vita_node_create(i64 %length, ptr %left, ptr %right, i64 0)
  ret ptr %node
}

define internal ptr @__vita_packed_array_new(ptr %data, i64 %length) {
entry:
  %array = call ptr @__vita_packed_wide_array_new(ptr %data, i64 %length, i64 4)
  ret ptr %array
}

define internal ptr @__vita_packed_wide_array_new(ptr %data, i64 %length, i64 %stride) {
entry:
  %node = call ptr @__vita_packed_node_new(ptr %data, i64 %length, i1 false, i64 %stride)
  %array = call ptr @__vita_map_wrap(i64 %length, ptr %node)
  ret ptr %array
}

; All leaves read the same fixed-size chunk, but each owns a separate backing
; so materialized cells and detached slots stay independent across leaves.
define internal ptr @__vita_packed_array_repeat(ptr %data, i64 %length) {
entry:
  %array = call ptr @__vita_packed_wide_array_repeat(ptr %data, i64 %length, i64 4)
  ret ptr %array
}

define internal ptr @__vita_packed_wide_array_repeat(ptr %data, i64 %length, i64 %stride) {
entry:
  %empty = icmp eq i64 %length, 0
  br i1 %empty, label %make.empty, label %packed
make.empty:
  %empty.map = call ptr @__vita_empty_array_new(i64 0)
  ret ptr %empty.map
packed:
  %node = call ptr @__vita_packed_node_new(ptr %data, i64 %length, i1 true, i64 %stride)
  %array = call ptr @__vita_map_wrap(i64 %length, ptr %node)
  ret ptr %array
}

%vita.packed_table = type { i64, [32 x { ptr, i1 }] }

; Only modules isolated from foreign maps use tagged tables. Other units preserve the
; sparse-list layout understood by independently compiled objects.
define internal ptr @__vita_packed_table(ptr %entries) {
entry:
  %address = ptrtoint ptr %entries to i64
  %tag = and i64 %address, 1
  %sparse = icmp eq i64 %tag, 0
  %base = and i64 %address, -2
  %table = inttoptr i64 %base to ptr
  %result = select i1 %sparse, ptr null, ptr %table
  ret ptr %result
}

define internal ptr @__vita_packed_table_slot(ptr %table, i64 %index) {
entry:
  %slot = getelementptr inbounds %vita.packed_table, ptr %table, i32 0, i32 1, i64 %index
  ret ptr %slot
}

; The scan can bypass lookup when one table covers every element of this
; view. Overrides take priority over all materialized default cells.
define internal ptr @__vita_packed_leaf_slots(ptr %node, ptr %backing) {
entry:
  %override.slot = call ptr @__vita_packed_override_slot(ptr %node)
  %overrides = load ptr, ptr %override.slot
  %none = icmp eq ptr %overrides, null
  br i1 %none, label %cached, label %inspect
cached:
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  br label %inspect
inspect:
  %entries = phi ptr [ %cache, %cached ], [ %overrides, %entry ]
  %table = call ptr @__vita_packed_table(ptr %entries)
  %missing = icmp eq ptr %table, null
  br i1 %missing, label %fallback, label %range
range:
  %offset = call i64 @__vita_packed_offset(ptr %node, i64 0)
  %length = call i64 @__vita_node_length(ptr %node)
  %ones.end = shl i64 1, %length
  %ones = sub i64 %ones.end, 1
  %interval = shl i64 %ones, %offset
  %presence = load i64, ptr %table
  %selected = and i64 %presence, %interval
  %covered = icmp eq i64 %selected, %interval
  br i1 %covered, label %direct, label %fallback
direct:
  %slot = call ptr @__vita_packed_table_slot(ptr %table, i64 %offset)
  ret ptr %slot
fallback:
  ret ptr null
}

define internal ptr @__vita_packed_table_set(ptr %table, i64 %index, ptr %cell) {
entry:
  %mask = load i64, ptr %table
  %bit = shl i64 1, %index
  %present = or i64 %mask, %bit
  store i64 %present, ptr %table
  %slot = call ptr @__vita_packed_table_slot(ptr %table, i64 %index)
  %value = insertvalue { ptr, i1 } zeroinitializer, ptr %cell, 0
  store { ptr, i1 } %value, ptr %slot
  ret ptr %slot
}

define internal ptr @__vita_packed_table_promote(ptr %list) {
entry:
  %table = call ptr @__vita_map_alloc(i64 520)
  store i64 0, ptr %table
  br label %walk
walk:
  %current = phi ptr [ %list, %entry ], [ %next, %move ]
  %empty = icmp eq ptr %current, null
  br i1 %empty, label %done, label %move
move:
  %next.slot = getelementptr inbounds %vita.packed_entry, ptr %current, i32 0, i32 1
  %next = load ptr, ptr %next.slot
  %index = load i64, ptr %current
  %old.slot = getelementptr inbounds %vita.packed_entry, ptr %current, i32 0, i32 2
  %cell = load ptr, ptr %old.slot
  call ptr @__vita_packed_table_set(ptr %table, i64 %index, ptr %cell)
  call void @free(ptr %current)
  br label %walk
done:
  ret ptr %table
}

define internal ptr @__vita_packed_find(ptr %list, i64 %index) {
entry:
  %table = call ptr @__vita_packed_table(ptr %list)
  %sparse = icmp eq ptr %table, null
  br i1 %sparse, label %walk, label %lookup
lookup:
  %mask = load i64, ptr %table
  %bit = shl i64 1, %index
  %value = and i64 %mask, %bit
  %present = icmp ne i64 %value, 0
  %table.slot = call ptr @__vita_packed_table_slot(ptr %table, i64 %index)
  %found = select i1 %present, ptr %table.slot, ptr null
  ret ptr %found
walk:
  %entry.ptr = phi ptr [ %list, %entry ], [ %next, %advance ]
  %empty = icmp eq ptr %entry.ptr, null
  br i1 %empty, label %miss, label %inspect
inspect:
  %at = load i64, ptr %entry.ptr
  %same = icmp eq i64 %at, %index
  br i1 %same, label %hit, label %advance
advance:
  %next.slot = getelementptr inbounds %vita.packed_entry, ptr %entry.ptr, i32 0, i32 1
  %next = load ptr, ptr %next.slot
  br label %walk
hit:
  %slot = getelementptr inbounds %vita.packed_entry, ptr %entry.ptr, i32 0, i32 2
  ret ptr %slot
miss:
  ret ptr null
}

define internal ptr @__vita_packed_push(ptr %list.slot, i64 %index, ptr %cell) {
entry:
  %list = load ptr, ptr %list.slot
  %table = call ptr @__vita_packed_table(ptr %list)
  %sparse = icmp eq ptr %table, null
  br i1 %sparse, label %consider, label %set
consider:
  %enabled = load i1, ptr @.vita.packed_tables
  br i1 %enabled, label %count, label %push
count:
  %remaining = phi i32 [ 8, %consider ], [ %fewer, %advance ]
  %current = phi ptr [ %list, %consider ], [ %next, %advance ]
  %full = icmp eq i32 %remaining, 0
  br i1 %full, label %promote, label %check
check:
  %empty = icmp eq ptr %current, null
  br i1 %empty, label %push, label %advance
advance:
  %next.ptr = getelementptr inbounds %vita.packed_entry, ptr %current, i32 0, i32 1
  %next = load ptr, ptr %next.ptr
  %fewer = sub i32 %remaining, 1
  br label %count
promote:
  %dense = call ptr @__vita_packed_table_promote(ptr %list)
  %base = ptrtoint ptr %dense to i64
  %tagged = or i64 %base, 1
  %encoded = inttoptr i64 %tagged to ptr
  store ptr %encoded, ptr %list.slot
  br label %set
set:
  %destination = phi ptr [ %table, %entry ], [ %dense, %promote ]
  %slot = call ptr @__vita_packed_table_set(ptr %destination, i64 %index, ptr %cell)
  ret ptr %slot
push:
  %entry.ptr = call ptr @__vita_map_alloc(i64 32)
  %next.slot = getelementptr inbounds %vita.packed_entry, ptr %entry.ptr, i32 0, i32 1
  %cell.slot = getelementptr inbounds %vita.packed_entry, ptr %entry.ptr, i32 0, i32 2
  store i64 %index, ptr %entry.ptr
  store ptr %list, ptr %next.slot
  %value = insertvalue { ptr, i1 } zeroinitializer, ptr %cell, 0
  store { ptr, i1 } %value, ptr %cell.slot
  store ptr %entry.ptr, ptr %list.slot
  ret ptr %cell.slot
}

define internal ptr @__vita_packed_override_slot(ptr %node) {
entry:
  %slot = getelementptr inbounds %vita.packed_leaf, ptr %node, i32 0, i32 5
  ret ptr %slot
}

define internal i64 @__vita_packed_offset(ptr %node, i64 %index) {
entry:
  %slot = getelementptr inbounds %vita.packed_leaf, ptr %node, i32 0, i32 4
  %start = load i64, ptr %slot
  %offset = add i64 %start, %index
  ret i64 %offset
}

define internal i64 @__vita_packed_value(ptr %backing, i64 %index) {
entry:
  %data.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 1
  %data.encoded = load ptr, ptr %data.slot
  %tagged = ptrtoint ptr %data.encoded to i64
  %tag = and i64 %tagged, 1
  %address = and i64 %tagged, -2
  %data = inttoptr i64 %address to ptr
  %narrow = icmp eq i64 %tag, 0
  br i1 %narrow, label %read32, label %read64
read32:
  %element32 = getelementptr inbounds i32, ptr %data, i64 %index
  %value32 = load i32, ptr %element32, align 4
  %extended = zext i32 %value32 to i64
  ret i64 %extended
read64:
  %element64 = getelementptr inbounds i64, ptr %data, i64 %index
  %value64 = load i64, ptr %element64, align 8
  ret i64 %value64
}

define internal ptr @__vita_packed_shared_at(ptr %backing, i64 %offset) {
entry:
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  %existing = call ptr @__vita_packed_find(ptr %cache, i64 %offset)
  %miss = icmp eq ptr %existing, null
  br i1 %miss, label %materialize, label %present
materialize:
  %value = call i64 @__vita_packed_value(ptr %backing, i64 %offset)
  %wide = zext i64 %value to i128
  %cell = call ptr @__vita_cell_new(i128 %wide, i1 false)
  %added = call ptr @__vita_packed_push(ptr %cache.slot, i64 %offset, ptr %cell)
  ret ptr %added
present:
  ret ptr %existing
}

define internal ptr @__vita_packed_at(ptr %node, ptr %backing, i64 %index, i1 %detach) {
entry:
  %override.slot = call ptr @__vita_packed_override_slot(ptr %node)
  %overrides = load ptr, ptr %override.slot
  %offset = call i64 @__vita_packed_offset(ptr %node, i64 %index)
  %current = call ptr @__vita_packed_find(ptr %overrides, i64 %offset)
  %miss = icmp eq ptr %current, null
  br i1 %miss, label %default, label %already
already:
  ret ptr %current
default:
  br i1 %detach, label %replace, label %keep
replace:
  ; The caller replaces this slot immediately and owns the new cell. The
  ; packed default may have no cell at all, and is not modified.
  %slot = call ptr @__vita_packed_push(ptr %override.slot, i64 %offset, ptr null)
  ret ptr %slot
keep:
  %shared = call ptr @__vita_packed_shared_at(ptr %backing, i64 %offset)
  ret ptr %shared
}

define internal i64 @__vita_read_i64_slot(ptr %slot) {
entry:
  %cell = load ptr, ptr %slot
  %data = getelementptr inbounds %vita.cell, ptr %cell, i32 0, i32 1
  %wide = load i128, ptr %data, align 8
  %result = trunc i128 %wide to i64
  ret i64 %result
}

define internal i64 @__vita_packed_read(ptr %node, ptr %backing, i64 %index) {
entry:
  %override.slot = call ptr @__vita_packed_override_slot(ptr %node)
  %overrides = load ptr, ptr %override.slot
  %offset = call i64 @__vita_packed_offset(ptr %node, i64 %index)
  %override = call ptr @__vita_packed_find(ptr %overrides, i64 %offset)
  %none = icmp eq ptr %override, null
  br i1 %none, label %look.cache, label %read
look.cache:
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  %cached = call ptr @__vita_packed_find(ptr %cache, i64 %offset)
  %missing = icmp eq ptr %cached, null
  br i1 %missing, label %original, label %read
read:
  %slot = phi ptr [ %override, %entry ], [ %cached, %look.cache ]
  %stored = call i64 @__vita_read_i64_slot(ptr %slot)
  ret i64 %stored
original:
  %packed = call i64 @__vita_packed_value(ptr %backing, i64 %offset)
  ret i64 %packed
}

define internal i32 @__vita_read_i32_slot(ptr %slot) {
entry:
  %cell = load ptr, ptr %slot
  %data = getelementptr inbounds %vita.cell, ptr %cell, i32 0, i32 1
  %value = load i32, ptr %data, align 8
  ret i32 %value
}

; Typed stride-four reads never decode or branch on the backing width.
; Most leaves have no materialized cells or detached writes. Check for
; their absence before entering either sparse lookup.
define internal i32 @__vita_packed_read_i32(ptr %node, ptr %backing, i64 %index) {
entry:
  %override.slot = call ptr @__vita_packed_override_slot(ptr %node)
  %overrides = load ptr, ptr %override.slot
  %offset = call i64 @__vita_packed_offset(ptr %node, i64 %index)
  %no.override = icmp eq ptr %overrides, null
  br i1 %no.override, label %look.cache, label %lookup.override
lookup.override:
  %override = call ptr @__vita_packed_find(ptr %overrides, i64 %offset)
  %missing.override = icmp eq ptr %override, null
  br i1 %missing.override, label %look.cache, label %read
look.cache:
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  %no.cache = icmp eq ptr %cache, null
  br i1 %no.cache, label %original, label %lookup.cache
lookup.cache:
  %cached = call ptr @__vita_packed_find(ptr %cache, i64 %offset)
  %missing.cache = icmp eq ptr %cached, null
  br i1 %missing.cache, label %original, label %read
read:
  %slot = phi ptr [ %override, %lookup.override ], [ %cached, %lookup.cache ]
  %stored = call i32 @__vita_read_i32_slot(ptr %slot)
  ret i32 %stored
original:
  %data.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 1
  %data = load ptr, ptr %data.slot
  %element = getelementptr inbounds i32, ptr %data, i64 %offset
  %packed = load i32, ptr %element, align 4
  ret i32 %packed
}

define internal void @__vita_packed_release_entries(ptr %list) {
entry:
  %table = call ptr @__vita_packed_table(ptr %list)
  %sparse = icmp eq ptr %table, null
  br i1 %sparse, label %walk, label %table.start
table.start:
  %mask = load i64, ptr %table
  br label %table.walk
table.walk:
  %bits = phi i64 [ %mask, %table.start ], [ %rest, %table.release ]
  %finished = icmp eq i64 %bits, 0
  br i1 %finished, label %table.free, label %table.release
table.release:
  %index = call i64 @llvm.cttz.i64(i64 %bits, i1 true)
  %slot = call ptr @__vita_packed_table_slot(ptr %table, i64 %index)
  %value = load ptr, ptr %slot
  call void @__vita_cell_release(ptr %value)
  %previous = sub i64 %bits, 1
  %rest = and i64 %bits, %previous
  br label %table.walk
table.free:
  call void @free(ptr %table)
  ret void
walk:
  %entry.ptr = phi ptr [ %list, %entry ], [ %next, %release ]
  %empty = icmp eq ptr %entry.ptr, null
  br i1 %empty, label %done, label %release
release:
  %next.slot = getelementptr inbounds %vita.packed_entry, ptr %entry.ptr, i32 0, i32 1
  %next = load ptr, ptr %next.slot
  %cell.slot = getelementptr inbounds %vita.packed_entry, ptr %entry.ptr, i32 0, i32 2
  %cell = load ptr, ptr %cell.slot
  call void @__vita_cell_release(ptr %cell)
  call void @free(ptr %entry.ptr)
  br label %walk
done:
  ret void
}

define internal void @__vita_packed_leaf_drop(ptr %node, ptr %backing) {
entry:
  %override.slot = call ptr @__vita_packed_override_slot(ptr %node)
  %overrides = load ptr, ptr %override.slot
  call void @__vita_packed_release_entries(ptr %overrides)
  %refs = load i64, ptr %backing
  %unique = icmp eq i64 %refs, 1
  br i1 %unique, label %free, label %release
release:
  %fewer = sub i64 %refs, 1
  store i64 %fewer, ptr %backing
  ret void
free:
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  call void @__vita_packed_release_entries(ptr %cache)
  call void @free(ptr %backing)
  ret void
}

define internal ptr @__vita_packed_slice(ptr %node, ptr %backing, i64 %start, i64 %length) {
entry:
  %offset = call i64 @__vita_packed_offset(ptr %node, i64 %start)
  %end = add i64 %offset, %length
  call void @__vita_cell_retain(ptr %backing)
  %copy = call ptr @__vita_packed_leaf_new(i64 %length, ptr %backing, i64 %offset)
  %from = call ptr @__vita_packed_override_slot(ptr %node)
  %list = load ptr, ptr %from
  %to = call ptr @__vita_packed_override_slot(ptr %copy)
  %table = call ptr @__vita_packed_table(ptr %list)
  %sparse = icmp eq ptr %table, null
  br i1 %sparse, label %walk, label %table.start
table.start:
  %presence = load i64, ptr %table
  %before.mask = shl i64 1, %offset
  %after = sub i64 0, %before.mask
  %end.mask = shl i64 1, %end
  %before = sub i64 %end.mask, 1
  %interval = and i64 %after, %before
  %mask = and i64 %presence, %interval
  br label %table.walk
table.walk:
  %bits = phi i64 [ %mask, %table.start ], [ %rest, %table.copy ]
  %finished = icmp eq i64 %bits, 0
  br i1 %finished, label %done, label %table.copy
table.copy:
  %index = call i64 @llvm.cttz.i64(i64 %bits, i1 true)
  %source = call ptr @__vita_packed_table_slot(ptr %table, i64 %index)
  %value = load ptr, ptr %source
  call void @__vita_cell_retain(ptr %value)
  call ptr @__vita_packed_push(ptr %to, i64 %index, ptr %value)
  %previous = sub i64 %bits, 1
  %rest = and i64 %bits, %previous
  br label %table.walk
walk:
  %entry.ptr = phi ptr [ %list, %entry ], [ %next, %advance ]
  %empty = icmp eq ptr %entry.ptr, null
  br i1 %empty, label %done, label %inspect
inspect:
  %at = load i64, ptr %entry.ptr
  %valid.low = icmp uge i64 %at, %offset
  %valid.high = icmp ult i64 %at, %end
  %include = and i1 %valid.low, %valid.high
  br i1 %include, label %retain, label %advance
retain:
  %slot = getelementptr inbounds %vita.packed_entry, ptr %entry.ptr, i32 0, i32 2
  %cell = load ptr, ptr %slot
  call void @__vita_cell_retain(ptr %cell)
  call ptr @__vita_packed_push(ptr %to, i64 %at, ptr %cell)
  br label %advance
advance:
  %next.slot = getelementptr inbounds %vita.packed_entry, ptr %entry.ptr, i32 0, i32 1
  %next = load ptr, ptr %next.slot
  br label %walk
done:
  ret ptr %copy
}

declare i64 @llvm.cttz.i64(i64, i1 immarg)
