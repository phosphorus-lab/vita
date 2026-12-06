; Packed leaves read immutable stride-four or stride-eight bytes until a cell
; needs identity. The backing tracks cells shared by every view. Each leaf
; tracks its detached overrides separately. Large repeat leaves use the same
; backing with one literal element and store their cells in sparse pages.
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
  %packed = call ptr @__vita_packed_literal_leaf(ptr %data, i64 %length, i64 %stride, i1 false)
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

define internal ptr @__vita_packed_literal_leaf(ptr %data, i64 %length, i64 %stride, i1 %repeat) {
entry:
  %backing = call ptr @__vita_map_alloc(i64 24)
  %data.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 1
  %cache = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  ; Non-isolated split units keep a 24-byte backing with an untagged data
  ; pointer. Four-byte literal alignment leaves two bits for new layouts.
  %wide = icmp eq i64 %stride, 8
  %width.tag = zext i1 %wide to i64
  %repeat.bit = zext i1 %repeat to i64
  %repeat.tag = shl i64 %repeat.bit, 1
  %tag = or i64 %width.tag, %repeat.tag
  %address = ptrtoint ptr %data to i64
  %tagged = or i64 %address, %tag
  %data.encoded = inttoptr i64 %tagged to ptr
  store ptr %data.encoded, ptr %data.slot
  store ptr null, ptr %cache
  %packed = call ptr @__vita_packed_leaf_new(i64 %length, ptr %backing, i64 0)
  ret ptr %packed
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

; The legacy repeat path uses one backing per 32-element leaf. Isolated
; units can represent the whole logical extent with one repeat backing.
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
  %enabled = load i1, ptr @.vita.packed_tables
  %large = icmp ugt i64 %length, 32
  %lazy = and i1 %enabled, %large
  br i1 %lazy, label %repeat, label %legacy
repeat:
  %run = call ptr @__vita_packed_literal_leaf(ptr %data, i64 %length, i64 %stride, i1 true)
  br label %wrap
legacy:
  %tree = call ptr @__vita_packed_node_new(ptr %data, i64 %length, i1 true, i64 %stride)
  br label %wrap
wrap:
  %node = phi ptr [ %run, %repeat ], [ %tree, %legacy ]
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
  %repeat = call i1 @__vita_packed_is_repeat(ptr %backing)
  br i1 %repeat, label %fallback, label %inspect.overrides
inspect.overrides:
  %override.slot = call ptr @__vita_packed_override_slot(ptr %node)
  %overrides = load ptr, ptr %override.slot
  %none = icmp eq ptr %overrides, null
  br i1 %none, label %cached, label %inspect
cached:
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  br label %inspect
inspect:
  %entries = phi ptr [ %cache, %cached ], [ %overrides, %inspect.overrides ]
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
  ; Override tables can contain inline scalars, while shared cache slots are cells.
  %cells = and i1 %covered, %none
  br i1 %cells, label %direct, label %fallback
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
  %slot = call ptr @__vita_packed_table_set(ptr %table, i64 %index, ptr null)
  %value = load { ptr, i1 }, ptr %old.slot
  store { ptr, i1 } %value, ptr %slot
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
  %address = and i64 %tagged, -4
  %data = inttoptr i64 %address to ptr
  %repeat.tag = and i64 %tagged, 2
  %repeat = icmp ne i64 %repeat.tag, 0
  %at = select i1 %repeat, i64 0, i64 %index
  %narrow = icmp eq i64 %tag, 0
  br i1 %narrow, label %read32, label %read64
read32:
  %element32 = getelementptr inbounds i32, ptr %data, i64 %at
  %value32 = load i32, ptr %element32, align 4
  %extended = zext i32 %value32 to i64
  ret i64 %extended
read64:
  %element64 = getelementptr inbounds i64, ptr %data, i64 %at
  %value64 = load i64, ptr %element64, align 8
  ret i64 %value64
}

define internal ptr @__vita_packed_shared_at(ptr %backing, i64 %offset) {
entry:
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  %existing = call ptr @__vita_packed_lookup(ptr %backing, ptr %cache, i64 %offset)
  %miss = icmp eq ptr %existing, null
  br i1 %miss, label %materialize, label %present
materialize:
  %value = call i64 @__vita_packed_value(ptr %backing, i64 %offset)
  %wide = zext i64 %value to i128
  %cell = call ptr @__vita_cell_new(i128 %wide, i1 false)
  %added = call ptr @__vita_packed_insert(ptr %backing, ptr %cache.slot, i64 %offset, ptr %cell)
  ret ptr %added
present:
  ret ptr %existing
}

define internal ptr @__vita_packed_at(ptr %node, ptr %backing, i64 %index, i1 %detach) {
entry:
  %override.slot = call ptr @__vita_packed_override_slot(ptr %node)
  %overrides = load ptr, ptr %override.slot
  %offset = call i64 @__vita_packed_offset(ptr %node, i64 %index)
  %current = call ptr @__vita_packed_lookup(ptr %backing, ptr %overrides, i64 %offset)
  %miss = icmp eq ptr %current, null
  br i1 %miss, label %default, label %already
already:
  br i1 %detach, label %discard, label %materialize
discard:
  ; The caller handles release of a boxed value and replaces the slot.
  %inline = call i1 @__vita_packed_slot_is_inline(ptr %current)
  br i1 %inline, label %reset, label %return
reset:
  store { ptr, i1 } zeroinitializer, ptr %current
  br label %return
materialize:
  call void @__vita_packed_materialize(ptr %current)
  br label %return
return:
  ret ptr %current
default:
  br i1 %detach, label %replace, label %keep
replace:
  ; The caller replaces this slot immediately and owns the new cell. The
  ; packed default may have no cell at all, and is not modified.
  %slot = call ptr @__vita_packed_insert(ptr %backing, ptr %override.slot, i64 %offset, ptr null)
  ret ptr %slot
keep:
  %shared = call ptr @__vita_packed_shared_at(ptr %backing, i64 %offset)
  ret ptr %shared
}

; A detached packed slot can hold all 64 scalar bits in its first word.
; The second field is false for every boxed packed slot, including legacy
; entries from split units. Dense array grants have a separate meaning.
define internal i1 @__vita_packed_slot_is_inline(ptr %slot) {
entry:
  %flag = getelementptr inbounds { ptr, i1 }, ptr %slot, i32 0, i32 1
  %inline = load i1, ptr %flag
  ret i1 %inline
}

define internal void @__vita_packed_materialize(ptr %slot) {
entry:
  %inline = call i1 @__vita_packed_slot_is_inline(ptr %slot)
  br i1 %inline, label %box, label %done
box:
  %bits = load i64, ptr %slot
  %data = zext i64 %bits to i128
  %cell = call ptr @__vita_cell_new(i128 %data, i1 false)
  %value = insertvalue { ptr, i1 } zeroinitializer, ptr %cell, 0
  store { ptr, i1 } %value, ptr %slot
  br label %done
done:
  ret void
}

define internal void @__vita_packed_release_slot(ptr %slot) {
entry:
  %inline = call i1 @__vita_packed_slot_is_inline(ptr %slot)
  br i1 %inline, label %done, label %release
release:
  %cell = load ptr, ptr %slot
  call void @__vita_cell_release(ptr %cell)
  br label %done
done:
  ret void
}

define internal i64 @__vita_packed_read_i64_slot(ptr %slot) {
entry:
  %inline = call i1 @__vita_packed_slot_is_inline(ptr %slot)
  br i1 %inline, label %scalar, label %boxed
scalar:
  %bits = load i64, ptr %slot
  ret i64 %bits
boxed:
  %value = call i64 @__vita_read_i64_slot(ptr %slot)
  ret i64 %value
}

define internal i32 @__vita_packed_read_i32_slot(ptr %slot) {
entry:
  %inline = call i1 @__vita_packed_slot_is_inline(ptr %slot)
  br i1 %inline, label %scalar, label %boxed
scalar:
  %bits = load i32, ptr %slot
  ret i32 %bits
boxed:
  %value = call i32 @__vita_read_i32_slot(ptr %slot)
  ret i32 %value
}

define internal void @__vita_packed_write_scalar_slot(ptr %slot, i64 %bits) {
entry:
  store i64 %bits, ptr %slot
  %flag = getelementptr inbounds { ptr, i1 }, ptr %slot, i32 0, i32 1
  store i1 true, ptr %flag
  ret void
}

define internal void @__vita_packed_write_scalar(ptr %node, ptr %backing, i64 %at, i64 %bits) {
entry:
  %offset = call i64 @__vita_packed_offset(ptr %node, i64 %at)
  %entries = call ptr @__vita_packed_override_slot(ptr %node)
  %current = load ptr, ptr %entries
  %slot = call ptr @__vita_packed_lookup(ptr %backing, ptr %current, i64 %offset)
  %missing = icmp eq ptr %slot, null
  br i1 %missing, label %insert, label %replace
insert:
  %new = call ptr @__vita_packed_insert(ptr %backing, ptr %entries, i64 %offset, ptr null)
  br label %write
replace:
  call void @__vita_packed_release_slot(ptr %slot)
  br label %write
write:
  %target = phi ptr [ %new, %insert ], [ %slot, %replace ]
  call void @__vita_packed_write_scalar_slot(ptr %target, i64 %bits)
  ret void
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
  %override = call ptr @__vita_packed_lookup(ptr %backing, ptr %overrides, i64 %offset)
  %none = icmp eq ptr %override, null
  br i1 %none, label %look.cache, label %read
look.cache:
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  %cached = call ptr @__vita_packed_lookup(ptr %backing, ptr %cache, i64 %offset)
  %missing = icmp eq ptr %cached, null
  br i1 %missing, label %original, label %read
read:
  %slot = phi ptr [ %override, %entry ], [ %cached, %look.cache ]
  %stored = call i64 @__vita_packed_read_i64_slot(ptr %slot)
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

; Typed stride-four reads only decode the repeat bit.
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
  %override = call ptr @__vita_packed_lookup(ptr %backing, ptr %overrides, i64 %offset)
  %missing.override = icmp eq ptr %override, null
  br i1 %missing.override, label %look.cache, label %read
look.cache:
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  %no.cache = icmp eq ptr %cache, null
  br i1 %no.cache, label %original, label %lookup.cache
lookup.cache:
  %cached = call ptr @__vita_packed_lookup(ptr %backing, ptr %cache, i64 %offset)
  %missing.cache = icmp eq ptr %cached, null
  br i1 %missing.cache, label %original, label %read
read:
  %slot = phi ptr [ %override, %lookup.override ], [ %cached, %lookup.cache ]
  %stored = call i32 @__vita_packed_read_i32_slot(ptr %slot)
  ret i32 %stored
original:
  %data.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 1
  %encoded = load ptr, ptr %data.slot
  %bits = ptrtoint ptr %encoded to i64
  %repeat.bit = and i64 %bits, 2
  %repeat = icmp ne i64 %repeat.bit, 0
  %address = and i64 %bits, -3
  %data = inttoptr i64 %address to ptr
  %at = select i1 %repeat, i64 0, i64 %offset
  %element = getelementptr inbounds i32, ptr %data, i64 %at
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
  call void @__vita_packed_release_slot(ptr %slot)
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
  call void @__vita_packed_release_slot(ptr %cell.slot)
  call void @free(ptr %entry.ptr)
  br label %walk
done:
  ret void
}

define internal void @__vita_packed_leaf_drop(ptr %node, ptr %backing) {
entry:
  %override.slot = call ptr @__vita_packed_override_slot(ptr %node)
  %overrides = load ptr, ptr %override.slot
  call void @__vita_packed_release_storage(ptr %backing, ptr %overrides)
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
  call void @__vita_packed_release_storage(ptr %backing, ptr %cache)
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
  %repeat = call i1 @__vita_packed_is_repeat(ptr %backing)
  br i1 %repeat, label %copy.repeat, label %inspect.entries
copy.repeat:
  call void @__vita_repeat_copy(ptr %list, ptr %to, i64 %offset, i64 %end)
  br label %done
inspect.entries:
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
  call void @__vita_packed_materialize(ptr %source)
  %value = load ptr, ptr %source
  call void @__vita_cell_retain(ptr %value)
  call ptr @__vita_packed_push(ptr %to, i64 %index, ptr %value)
  %previous = sub i64 %bits, 1
  %rest = and i64 %bits, %previous
  br label %table.walk
walk:
  %entry.ptr = phi ptr [ %list, %inspect.entries ], [ %next, %advance ]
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
  call void @__vita_packed_materialize(ptr %slot)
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

; Repeat backings use a compressed binary trie of 32-position pages for
; both shared cells and detached overrides. The absolute page number is the
; key, so offset views keep the same shared identities. At a branch, the
; second field is its highest differing bit and the key belongs to one
; child. At a leaf, the bit is zero and the left pointer holds the entries.
%vita.repeat_page = type { i64, i64, ptr, ptr }

define internal i1 @__vita_packed_is_repeat(ptr %backing) {
entry:
  %data.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 1
  %data = load ptr, ptr %data.slot
  %address = ptrtoint ptr %data to i64
  %bit = and i64 %address, 2
  %repeat = icmp ne i64 %bit, 0
  ret i1 %repeat
}

; A run of compound stores reads the backing cache by absolute page, while
; reading its own detached entries from the writable table.
define internal ptr @__vita_repeat_cached_entries(ptr %backing, i64 %offset) {
entry:
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  %empty = icmp eq ptr %cache, null
  br i1 %empty, label %missing, label %locate
locate:
  %page = lshr i64 %offset, 5
  %slot = call ptr @__vita_repeat_page_slot(ptr %cache, i64 %page)
  %absent = icmp eq ptr %slot, null
  br i1 %absent, label %missing, label %found
found:
  %entries = load ptr, ptr %slot
  ret ptr %entries
missing:
  ret ptr null
}

define internal i64 @__vita_repeat_read_scalar(ptr %table, ptr %cached, i64 %lane, i64 %default) alwaysinline {
entry:
  %mask = load i64, ptr %table
  %bit = shl i64 1, %lane
  %selected = and i64 %mask, %bit
  %present = icmp ne i64 %selected, 0
  br i1 %present, label %override, label %cache
override:
  %slot = call ptr @__vita_packed_table_slot(ptr %table, i64 %lane)
  %overridden = call i64 @__vita_packed_read_i64_slot(ptr %slot)
  ret i64 %overridden
cache:
  %empty = icmp eq ptr %cached, null
  br i1 %empty, label %base, label %lookup
lookup:
  %cell = call ptr @__vita_packed_find(ptr %cached, i64 %lane)
  %missing = icmp eq ptr %cell, null
  br i1 %missing, label %base, label %materialized
materialized:
  %shared = call i64 @__vita_read_i64_slot(ptr %cell)
  ret i64 %shared
base:
  ret i64 %default
}

define internal ptr @__vita_packed_lookup(ptr %backing, ptr %entries, i64 %offset) {
entry:
  %empty = icmp eq ptr %entries, null
  br i1 %empty, label %miss, label %classify
classify:
  %repeat = call i1 @__vita_packed_is_repeat(ptr %backing)
  br i1 %repeat, label %paged, label %regular
paged:
  %page = lshr i64 %offset, 5
  %page.slot = call ptr @__vita_repeat_page_slot(ptr %entries, i64 %page)
  %missing = icmp eq ptr %page.slot, null
  br i1 %missing, label %miss, label %found
found:
  %page.entries = load ptr, ptr %page.slot
  %within = and i64 %offset, 31
  %run.cell = call ptr @__vita_packed_find(ptr %page.entries, i64 %within)
  ret ptr %run.cell
regular:
  %cell = call ptr @__vita_packed_find(ptr %entries, i64 %offset)
  ret ptr %cell
miss:
  ret ptr null
}

define internal ptr @__vita_packed_insert(ptr %backing, ptr %entries, i64 %offset, ptr %cell) {
entry:
  %repeat = call i1 @__vita_packed_is_repeat(ptr %backing)
  br i1 %repeat, label %paged, label %regular
paged:
  %run.slot = call ptr @__vita_repeat_insert(ptr %entries, i64 %offset, ptr %cell)
  ret ptr %run.slot
regular:
  %slot = call ptr @__vita_packed_push(ptr %entries, i64 %offset, ptr %cell)
  ret ptr %slot
}

define internal ptr @__vita_repeat_page_slot(ptr %root, i64 %page) {
entry:
  br label %walk
walk:
  %node = phi ptr [ %root, %entry ], [ %child, %descend ]
  %split.slot = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 1
  %split = load i64, ptr %split.slot
  %leaf = icmp eq i64 %split, 0
  br i1 %leaf, label %match, label %descend
descend:
  %child.slot = call ptr @__vita_repeat_child_slot(ptr %node, i64 %page, i64 %split)
  %child = load ptr, ptr %child.slot
  br label %walk
match:
  %key = load i64, ptr %node
  %same = icmp eq i64 %key, %page
  %entries = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 2
  %result = select i1 %same, ptr %entries, ptr null
  ret ptr %result
}

define internal ptr @__vita_repeat_child_slot(ptr %node, i64 %page, i64 %split) {
entry:
  %bit = and i64 %page, %split
  %left = icmp eq i64 %bit, 0
  %children = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 2
  %position = select i1 %left, i64 0, i64 1
  %slot = getelementptr inbounds ptr, ptr %children, i64 %position
  ret ptr %slot
}

define internal ptr @__vita_repeat_insert(ptr %root, i64 %index, ptr %cell) {
entry:
  %page = lshr i64 %index, 5
  %within = and i64 %index, 31
  %entries = call ptr @__vita_repeat_page_ensure(ptr %root, i64 %page)
  %result = call ptr @__vita_packed_push(ptr %entries, i64 %within, ptr %cell)
  ret ptr %result
}

define internal ptr @__vita_repeat_page_ensure(ptr %root, i64 %page) {
entry:
  br label %walk
walk:
  %slot = phi ptr [ %root, %entry ], [ %child.slot, %descend ]
  %node = load ptr, ptr %slot
  %none = icmp eq ptr %node, null
  br i1 %none, label %first, label %compare
compare:
  %key = load i64, ptr %node
  %split.slot = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 1
  %split = load i64, ptr %split.slot
  %difference = xor i64 %page, %key
  %leaf = icmp eq i64 %split, 0
  %equal = icmp eq i64 %difference, 0
  %same.page = and i1 %leaf, %equal
  br i1 %same.page, label %existing, label %check.split
check.split:
  ; Differences at the split bit itself select the right child. Larger
  ; differences need a new branch above this subtree.
  %prefix.start = shl i64 %split, 1
  %new.branch = icmp uge i64 %difference, %prefix.start
  br i1 %new.branch, label %branch, label %descend
descend:
  %child.slot = call ptr @__vita_repeat_child_slot(ptr %node, i64 %page, i64 %split)
  br label %walk
existing:
  %entries = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 2
  br label %insert
first:
  %initial = call ptr @__vita_repeat_new_page(i64 %page)
  store ptr %initial, ptr %slot
  %initial.entries = getelementptr inbounds %vita.repeat_page, ptr %initial, i32 0, i32 2
  br label %insert
branch:
  %leading = call i64 @llvm.ctlz.i64(i64 %difference, i1 true)
  %bit.index = sub i64 63, %leading
  %new.split = shl i64 1, %bit.index
  %new.parent = call ptr @__vita_repeat_new_page(i64 %key)
  %new.split.slot = getelementptr inbounds %vita.repeat_page, ptr %new.parent, i32 0, i32 1
  store i64 %new.split, ptr %new.split.slot
  %new.child = call ptr @__vita_repeat_new_page(i64 %page)
  %old.position = call ptr @__vita_repeat_child_slot(ptr %new.parent, i64 %key, i64 %new.split)
  %new.position = call ptr @__vita_repeat_child_slot(ptr %new.parent, i64 %page, i64 %new.split)
  store ptr %node, ptr %old.position
  store ptr %new.child, ptr %new.position
  store ptr %new.parent, ptr %slot
  %new.entries = getelementptr inbounds %vita.repeat_page, ptr %new.child, i32 0, i32 2
  br label %insert
insert:
  %destination = phi ptr [ %entries, %existing ], [ %initial.entries, %first ], [ %new.entries, %branch ]
  ret ptr %destination
}

; A verified, unique writer may use one detached page for a run of stores.
; Restrict the run to the active view and one absolute page. Short runs
; use the ordinary slot path and preserve sparse allocation.
define internal { i1, i64 } @__vita_repeat_write_range(ptr %node, ptr %backing, i64 %at, i64 %length) {
entry:
  %packed = icmp ne ptr %backing, null
  br i1 %packed, label %classify, label %ordinary
classify:
  %repeat = call i1 @__vita_packed_is_repeat(ptr %backing)
  br i1 %repeat, label %range, label %ordinary
range:
  %absolute = call i64 @__vita_packed_offset(ptr %node, i64 %at)
  %start = and i64 %absolute, 31
  %available = sub i64 32, %start
  %less = icmp ult i64 %length, %available
  %count = select i1 %less, i64 %length, i64 %available
  %full = icmp ugt i64 %count, 8
  %eligible = insertvalue { i1, i64 } zeroinitializer, i1 %full, 0
  %result = insertvalue { i1, i64 } %eligible, i64 %count, 1
  ret { i1, i64 } %result
ordinary:
  %fallback = insertvalue { i1, i64 } zeroinitializer, i64 %length, 1
  ret { i1, i64 } %fallback
}

define internal ptr @__vita_repeat_write_table(ptr %node, i64 %absolute) {
entry:
  %page = lshr i64 %absolute, 5
  %overrides = call ptr @__vita_packed_override_slot(ptr %node)
  %page.slot = call ptr @__vita_repeat_page_ensure(ptr %overrides, i64 %page)
  %entries = load ptr, ptr %page.slot
  %table = call ptr @__vita_packed_table(ptr %entries)
  %sparse = icmp eq ptr %table, null
  br i1 %sparse, label %promote, label %ready
promote:
  %created = call ptr @__vita_packed_table_promote(ptr %entries)
  %address = ptrtoint ptr %created to i64
  %tagged = or i64 %address, 1
  %encoded = inttoptr i64 %tagged to ptr
  store ptr %encoded, ptr %page.slot
  ret ptr %created
ready:
  ret ptr %table
}

define internal void @__vita_repeat_write_scalar(ptr %table, i64 %at, i64 %bits) {
entry:
  %mask = load i64, ptr %table
  %bit = shl i64 1, %at
  %before = and i64 %mask, %bit
  %present = icmp ne i64 %before, 0
  %slot = call ptr @__vita_packed_table_slot(ptr %table, i64 %at)
  br i1 %present, label %replace, label %insert
replace:
  call void @__vita_packed_release_slot(ptr %slot)
  br label %write
insert:
  %marked = or i64 %mask, %bit
  store i64 %marked, ptr %table
  br label %write
write:
  call void @__vita_packed_write_scalar_slot(ptr %slot, i64 %bits)
  ret void
}

define internal ptr @__vita_repeat_new_page(i64 %page) {
entry:
  %node = call ptr @__vita_map_alloc(i64 32)
  %split = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 1
  %left = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 2
  store i64 %page, ptr %node
  store i64 0, ptr %split
  store ptr null, ptr %left
  ret ptr %node
}

define internal void @__vita_packed_release_storage(ptr %backing, ptr %entries) {
entry:
  %empty = icmp eq ptr %entries, null
  br i1 %empty, label %done, label %classify
classify:
  %repeat = call i1 @__vita_packed_is_repeat(ptr %backing)
  br i1 %repeat, label %paged, label %regular
paged:
  call void @__vita_repeat_release(ptr %entries)
  ret void
regular:
  call void @__vita_packed_release_entries(ptr %entries)
  ret void
done:
  ret void
}

define internal void @__vita_repeat_release(ptr %node) {
entry:
  %split.slot = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 1
  %left.slot = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 2
  %split = load i64, ptr %split.slot
  %left = load ptr, ptr %left.slot
  %leaf = icmp eq i64 %split, 0
  br i1 %leaf, label %release.entries, label %descend
release.entries:
  call void @__vita_packed_release_entries(ptr %left)
  br label %done
descend:
  %right.slot = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 3
  %right = load ptr, ptr %right.slot
  call void @__vita_repeat_release(ptr %left)
  call void @__vita_repeat_release(ptr %right)
  br label %done
done:
  call void @free(ptr %node)
  ret void
}

define internal void @__vita_repeat_copy(ptr %node, ptr %to, i64 %start, i64 %end) {
entry:
  %empty = icmp eq ptr %node, null
  br i1 %empty, label %done, label %range
range:
  %page = load i64, ptr %node
  %split.slot = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 1
  %split = load i64, ptr %split.slot
  %span = shl i64 %split, 1
  %tail = sub i64 %span, 1
  %leaf = icmp eq i64 %split, 0
  %mask = select i1 %leaf, i64 0, i64 %tail
  %prefix = xor i64 %mask, -1
  %min.page = and i64 %page, %prefix
  %max.page = or i64 %page, %mask
  %first = shl i64 %min.page, 5
  %past.last.page = add i64 %max.page, 1
  %past.last = shl i64 %past.last.page, 5
  %reaches.start = icmp ugt i64 %past.last, %start
  %before.end = icmp ult i64 %first, %end
  %overlaps = and i1 %reaches.start, %before.end
  br i1 %overlaps, label %inspect, label %done
inspect:
  %left.slot = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  br i1 %leaf, label %walk, label %descend
descend:
  %right.slot = getelementptr inbounds %vita.repeat_page, ptr %node, i32 0, i32 3
  %right = load ptr, ptr %right.slot
  call void @__vita_repeat_copy(ptr %left, ptr %to, i64 %start, i64 %end)
  call void @__vita_repeat_copy(ptr %right, ptr %to, i64 %start, i64 %end)
  br label %done
walk:
  %at = phi i64 [ 0, %inspect ], [ %next, %advance ]
  %index = add i64 %first, %at
  %after.start = icmp uge i64 %index, %start
  %within.end = icmp ult i64 %index, %end
  %within = and i1 %after.start, %within.end
  br i1 %within, label %lookup, label %advance
lookup:
  %from = call ptr @__vita_packed_find(ptr %left, i64 %at)
  %present = icmp ne ptr %from, null
  br i1 %present, label %retain, label %advance
retain:
  call void @__vita_packed_materialize(ptr %from)
  %cell = load ptr, ptr %from
  call void @__vita_cell_retain(ptr %cell)
  call ptr @__vita_repeat_insert(ptr %to, i64 %index, ptr %cell)
  br label %advance
advance:
  %next = add i64 %at, 1
  %finished = icmp eq i64 %next, 32
  br i1 %finished, label %done, label %walk
done:
  ret void
}

declare i64 @llvm.ctlz.i64(i64, i1 immarg)
