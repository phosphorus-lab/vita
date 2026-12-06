; A map owns a persistent tree of slot chunks. Branches reuse unchanged subtrees.
%vita.map = type { i64, i64, ptr }
%vita.empty.map = type { %vita.map, i64, [0 x i64] }
%vita.node = type { i64, i64, ptr, ptr, [0 x { ptr, i1 }] }
%vita.aggregate = type { %vita.map, %vita.node }

define internal ptr @__vita_map_alloc(i64 %bytes) {
entry:
  %storage = call ptr @malloc(i64 %bytes)
  %valid = icmp ne ptr %storage, null
  br i1 %valid, label %init, label %failure
failure:
  call void @__vita_fail(ptr @.vita.allocation_failure, i64 24)
  unreachable
init:
  store i64 1, ptr %storage
  ret ptr %storage
}

define internal ptr @__vita_node_create(i64 %length, ptr %left, ptr %right, i64 %payload) {
entry:
  %bytes = add i64 %payload, 32
  %node = call ptr @__vita_map_alloc(i64 %bytes)
  %size.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 1
  %left.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 2
  %right.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 3
  store i64 %length, ptr %size.slot
  store ptr %left, ptr %left.slot
  store ptr %right, ptr %right.slot
  ret ptr %node
}

define internal ptr @__vita_node_leaf(i64 %length) {
entry:
  %payload = mul i64 %length, 16
  %node = call ptr @__vita_node_create(i64 %length, ptr null, ptr null, i64 %payload)
  ret ptr %node
}

define internal ptr @__vita_node_new(i64 %length, i1 %zeroed, i64 %capacity) {
entry:
  %leaf = icmp ule i64 %length, %capacity
  br i1 %leaf, label %dense, label %branch
dense:
  %chunk = call ptr @__vita_node_leaf(i64 %length)
  br i1 %zeroed, label %clear, label %done
clear:
  %index = phi i64 [ 0, %dense ], [ %next, %clear ]
  %slot = call ptr @__vita_chunk_at(ptr %chunk, i64 %index)
  store { ptr, i1 } zeroinitializer, ptr %slot
  %next = add i64 %index, 1
  %complete = icmp eq i64 %next, %length
  br i1 %complete, label %done, label %clear
done:
  ret ptr %chunk
branch:
  %mid = lshr i64 %length, 1
  %rest = sub i64 %length, %mid
  %left = call ptr @__vita_node_new(i64 %mid, i1 %zeroed, i64 %capacity)
  %right = call ptr @__vita_node_new(i64 %rest, i1 %zeroed, i64 %capacity)
  %node = call ptr @__vita_node_create(i64 %length, ptr %left, ptr %right, i64 0)
  ret ptr %node
}

define internal ptr @__vita_map_wrap(i64 %length, ptr %root) {
entry:
  %map = call ptr @__vita_map_alloc(i64 24)
  %size.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 1
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  store i64 %length, ptr %size.slot
  store ptr %root, ptr %root.slot
  ret ptr %map
}

; The map and its initial leaf have independent reference counts. Both keep
; the allocation alive because replacement can share the leaf with another map.
; Bit 62 identifies an embedded count; cycle detection reserves bit 63.
define internal ptr @__vita_aggregate_new(i64 %length) {
entry:
  %payload = mul i64 %length, 16
  %bytes = add i64 %payload, 56
  %map = call ptr @__vita_map_alloc(i64 %bytes)
  call void @__vita_aggregate_init(ptr %map, i64 %length, i64 4611686018427387905)
  ret ptr %map
}

; A two-slot enum is 88 bytes. Its payload has the same map/leaf layout
; and independent identities. Bits 61 and 60 identify the pair and payload.
; The preceding word counts the four map/leaf components still alive.
define internal ptr @__vita_enum_record_new(i64 %length) {
entry:
  %payload = mul i64 %length, 16
  %bytes = add i64 %payload, 152
  %storage = call ptr @__vita_map_alloc(i64 %bytes)
  store i64 4, ptr %storage
  %enum = getelementptr inbounds i8, ptr %storage, i64 8
  %record = getelementptr inbounds i8, ptr %enum, i64 88
  call void @__vita_aggregate_init(ptr %enum, i64 2, i64 6917529027641081857)
  call void @__vita_aggregate_init(ptr %record, i64 %length, i64 8070450532247928833)
  ret ptr %enum
}

define internal ptr @__vita_enum_record_payload(ptr %enum) {
entry:
  %payload = getelementptr inbounds i8, ptr %enum, i64 88
  ret ptr %payload
}

define internal void @__vita_aggregate_init(ptr %map, i64 %length, i64 %refs) {
entry:
  %root = getelementptr inbounds %vita.aggregate, ptr %map, i32 0, i32 1
  %map.length = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 1
  %map.root = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %leaf.length = getelementptr inbounds %vita.node, ptr %root, i32 0, i32 1
  %leaf.left = getelementptr inbounds %vita.node, ptr %root, i32 0, i32 2
  %leaf.right = getelementptr inbounds %vita.node, ptr %root, i32 0, i32 3
  store i64 %refs, ptr %map
  store i64 %length, ptr %map.length
  store ptr %root, ptr %map.root
  store i64 %refs, ptr %root
  store i64 %length, ptr %leaf.length
  store ptr null, ptr %leaf.left
  store ptr null, ptr %leaf.right
  ret void
}

define internal ptr @__vita_record_take_storage(ptr %cache) {
entry:
  %previous = load ptr, ptr %cache
  store ptr null, ptr %cache
  ret ptr %previous
}

define internal ptr @__vita_aggregate_initial_slot(ptr %map, i64 %index) {
entry:
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %root = load ptr, ptr %root.slot
  %slot = call ptr @__vita_chunk_at(ptr %root, i64 %index)
  ret ptr %slot
}

define internal i1 @__vita_map_has_one_owner(i64 %references) {
entry:
  %enabled = load i1, ptr @.vita.compact_aggregates
  %pairs = load i1, ptr @.vita.coalesced_enum_payloads
  %compact.mask = select i1 %pairs, i64 -8070450532247928833, i64 -4611686018427387905
  %mask = select i1 %enabled, i64 %compact.mask, i64 -1
  %count = and i64 %references, %mask
  %last = icmp eq i64 %count, 1
  ret i1 %last
}

define internal void @__vita_map_free_component(ptr %component, i64 %sibling.offset, i64 %allocation.offset) {
entry:
  %enabled = load i1, ptr @.vita.compact_aggregates
  br i1 %enabled, label %test, label %free
test:
  %references = load i64, ptr %component
  %flag = and i64 %references, 4611686018427387904
  %embedded = icmp ne i64 %flag, 0
  br i1 %embedded, label %kind, label %free
kind:
  %pair.flag = and i64 %references, 2305843009213693952
  %has.flag = icmp ne i64 %pair.flag, 0
  %pairs = load i1, ptr @.vita.coalesced_enum_payloads
  %paired = and i1 %has.flag, %pairs
  br i1 %paired, label %pair, label %shared
pair:
  %map = getelementptr inbounds i8, ptr %component, i64 %allocation.offset
  %payload.flag = and i64 %references, 1152921504606846976
  %payload = icmp ne i64 %payload.flag, 0
  %pair.offset = select i1 %payload, i64 -96, i64 -8
  %pair.base = getelementptr inbounds i8, ptr %map, i64 %pair.offset
  ; Distinct components can be destroyed independently after extraction or
  ; replacement. The last completed destruction owns the allocation.
  %workers = load i1, ptr @.vita.coalesced_enum_workers
  br i1 %workers, label %pair.atomic, label %pair.serial
pair.atomic:
  %atomic.live = atomicrmw sub ptr %pair.base, i64 1 acq_rel
  br label %pair.test
pair.serial:
  %serial.live = load i64, ptr %pair.base
  %remaining = sub i64 %serial.live, 1
  store i64 %remaining, ptr %pair.base
  br label %pair.test
pair.test:
  %live = phi i64 [ %atomic.live, %pair.atomic ], [ %serial.live, %pair.serial ]
  %pair.dead = icmp eq i64 %live, 1
  br i1 %pair.dead, label %free, label %done
shared:
  ; A zero count records complete destruction. The other component may still
  ; have references or be queued for destruction.
  store i64 0, ptr %component
  %sibling = getelementptr inbounds i8, ptr %component, i64 %sibling.offset
  %sibling.references = load i64, ptr %sibling
  %last = icmp eq i64 %sibling.references, 0
  %allocation = getelementptr inbounds i8, ptr %component, i64 %allocation.offset
  br i1 %last, label %free, label %done
done:
  ret void
free:
  %base = phi ptr [ %component, %entry ], [ %component, %test ], [ %allocation, %shared ], [ %pair.base, %pair.test ]
  call void @free(ptr %base)
  ret void
}

define internal ptr @__vita_array_new(i64 %length) {
entry:
  %empty = icmp eq i64 %length, 0
  br i1 %empty, label %make.empty, label %create
make.empty:
  %empty.map = call ptr @__vita_empty_array_new(i64 0)
  ret ptr %empty.map
create:
  %root = call ptr @__vita_node_new(i64 %length, i1 false, i64 32)
  %map = call ptr @__vita_map_wrap(i64 %length, ptr %root)
  ret ptr %map
}

; A numeric row filled through a containing map uses larger leaves. Cap the
; size so detaching one shared row never copies more than 4 KiB of slots.
define internal ptr @__vita_row_new(i64 %length, i1 %zeroed) {
entry:
  %root = call ptr @__vita_node_new(i64 %length, i1 %zeroed, i64 256)
  %map = call ptr @__vita_map_wrap(i64 %length, ptr %root)
  ret ptr %map
}

; Repeat initialization can exit early. Null entries make every slot safe
; for normal array destruction as soon as the map has been allocated.
define internal ptr @__vita_array_zeroed(i64 %length) {
entry:
  %root = call ptr @__vita_node_new(i64 %length, i1 true, i64 32)
  %map = call ptr @__vita_map_wrap(i64 %length, ptr %root)
  ret ptr %map
}

; Empty arrays have no child map to carry the remaining shape.
define internal ptr @__vita_empty_array_new(i64 %trailing.rank) {
entry:
  %extra = mul i64 %trailing.rank, 8
  %size = add i64 %extra, 32
  %map = call ptr @__vita_map_alloc(i64 %size)
  %size.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 1
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  store i64 0, ptr %size.slot
  store ptr null, ptr %root.slot
  %rank = getelementptr inbounds %vita.empty.map, ptr %map, i32 0, i32 1
  store i64 %trailing.rank, ptr %rank
  ret ptr %map
}

define internal ptr @__vita_empty_extent_at(ptr %map, i64 %index) {
entry:
  %slot = getelementptr inbounds %vita.empty.map, ptr %map, i32 0, i32 2, i64 %index
  ret ptr %slot
}

; A compact enum keeps its tag in the map header. The corresponding leaf
; entry is null so generic traversal and release can still walk the leaf.
; The marker is above any possible array length on the target.
define internal i64 @__vita_map_header(ptr %map) {
entry:
  %slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 1
  %header = load i64, ptr %slot
  ret i64 %header
}

define internal void @__vita_map_set_header(ptr %map, i64 %header) {
entry:
  %slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 1
  store i64 %header, ptr %slot
  ret void
}

define internal i64 @__vita_array_length(ptr %map) {
entry:
  %header = call i64 @__vita_map_header(ptr %map)
  %tagged = icmp slt i64 %header, 0
  %enabled = load i1, ptr @.vita.inline_enum_headers
  %inline = and i1 %enabled, %tagged
  %enum.length = and i64 %header, 3
  %length = select i1 %inline, i64 %enum.length, i64 %header
  ret i64 %length
}

define internal i64 @__vita_enum_get_tag(ptr %map) {
entry:
  %header = call i64 @__vita_map_header(ptr %map)
  %tagged = icmp slt i64 %header, 0
  %enabled = load i1, ptr @.vita.inline_enum_headers
  %inline = and i1 %enabled, %tagged
  br i1 %inline, label %read.header, label %read.slot
read.header:
  %encoded = and i64 %header, 9223372036854775807
  %tag = lshr i64 %encoded, 2
  ret i64 %tag
read.slot:
  %slot = call ptr @__vita_array_at(ptr %map, i64 0)
  %cell = load ptr, ptr %slot
  %data = getelementptr inbounds %vita.cell, ptr %cell, i32 0, i32 1
  %legacy.tag = load i64, ptr %data, align 8
  ret i64 %legacy.tag
}

; Set on a fully initialized compact leaf that contains any inline fields.
define internal void @__vita_mark_inline_fields(ptr %map) {
entry:
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %root = load ptr, ptr %root.slot
  %size.slot = getelementptr inbounds %vita.node, ptr %root, i32 0, i32 1
  %size = load i64, ptr %size.slot
  %marked = or i64 %size, -9223372036854775808
  store i64 %marked, ptr %size.slot
  ret void
}

define internal i64 @__vita_node_length(ptr %node) {
entry:
  %slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 1
  %header = load i64, ptr %slot
  %enabled = load i1, ptr @.vita.inline_record_fields
  %mask = select i1 %enabled, i64 9223372036854775807, i64 -1
  %length = and i64 %header, %mask
  ret i64 %length
}

; On an ordinary scalar update the local's old slot has been released.
; The current update and one field must own the only two references.
; Keep the field's old bits inline so the update can reuse its own cell.
define internal void @__vita_detach_record_scalar(ptr %map, i64 %field, ptr %cell) {
entry:
  %refs = load i64, ptr %cell
  %pair = icmp eq i64 %refs, 2
  br i1 %pair, label %check.slot, label %done
check.slot:
  %slot = call ptr @__vita_aggregate_initial_slot(ptr %map, i64 %field)
  %old = load ptr, ptr %slot
  %matches = icmp eq ptr %old, %cell
  br i1 %matches, label %check.data, label %done
check.data:
  %address = getelementptr inbounds %vita.cell, ptr %cell, i32 0, i32 1
  %data = load i128, ptr %address, align 8
  %fits = icmp ult i128 %data, 9223372036854775808
  br i1 %fits, label %detach, label %done
detach:
  %bits = trunc i128 %data to i64
  %shifted = shl i64 %bits, 1
  %tagged = or i64 %shifted, 1
  %inline = inttoptr i64 %tagged to ptr
  store ptr %inline, ptr %slot
  call void @__vita_mark_inline_fields(ptr %map)
  call void @__vita_cell_release(ptr %cell)
  br label %done
done:
  ret void
}

define internal i1 @__vita_node_has_inline_fields(ptr %node) {
entry:
  %enabled = load i1, ptr @.vita.inline_record_fields
  br i1 %enabled, label %inspect, label %disabled
inspect:
  %slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 1
  %header = load i64, ptr %slot
  %inline = icmp slt i64 %header, 0
  ret i1 %inline
disabled:
  ret i1 false
}

define internal ptr @__vita_chunk_at(ptr %node, i64 %index) {
entry:
  %slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 4, i64 %index
  ret ptr %slot
}

define internal { ptr, i64 } @__vita_node_find_leaf(ptr %node, i64 %index) {
entry:
  %left.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  %leaf = icmp eq ptr %left, null
  br i1 %leaf, label %found, label %branch
found:
  %pointer = insertvalue { ptr, i64 } zeroinitializer, ptr %node, 0
  %result = insertvalue { ptr, i64 } %pointer, i64 %index, 1
  ret { ptr, i64 } %result
branch:
  %length = call i64 @__vita_node_length(ptr %left)
  %in.left = icmp ult i64 %index, %length
  br i1 %in.left, label %go.left, label %go.right
go.left:
  %first = call { ptr, i64 } @__vita_node_find_leaf(ptr %left, i64 %index)
  ret { ptr, i64 } %first
go.right:
  %right.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 3
  %right = load ptr, ptr %right.slot
  %rest = sub i64 %index, %length
  %last = call { ptr, i64 } @__vita_node_find_leaf(ptr %right, i64 %rest)
  ret { ptr, i64 } %last
}

define internal { ptr, i64 } @__vita_array_find_leaf(ptr %map, i64 %index) {
entry:
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %root = load ptr, ptr %root.slot
  %leaf = call { ptr, i64 } @__vita_node_find_leaf(ptr %root, i64 %index)
  ret { ptr, i64 } %leaf
}

; A leaf pointer can be held without retains only while the ordinary
; writer owns every node on its path and the region cannot expose aliases.
define internal { ptr, i64 } @__vita_array_find_unique_leaf(ptr %map, i64 %index) {
entry:
  %map.refs = load i64, ptr %map
  %map.unique = call i1 @__vita_map_has_one_owner(i64 %map.refs)
  br i1 %map.unique, label %root, label %shared
root:
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %root.node = load ptr, ptr %root.slot
  br label %walk
walk:
  %node = phi ptr [ %root.node, %root ], [ %child, %branch ]
  %at = phi i64 [ %index, %root ], [ %child.index, %branch ]
  %refs = load i64, ptr %node
  %unique = call i1 @__vita_map_has_one_owner(i64 %refs)
  br i1 %unique, label %inspect, label %shared
inspect:
  %left.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  %leaf = icmp eq ptr %left, null
  br i1 %leaf, label %found, label %branch
branch:
  %left.length = call i64 @__vita_node_length(ptr %left)
  %right = call ptr @__vita_node_right(ptr %node)
  %in.left = icmp ult i64 %at, %left.length
  %rest = sub i64 %at, %left.length
  %child = select i1 %in.left, ptr %left, ptr %right
  %child.index = select i1 %in.left, i64 %at, i64 %rest
  br label %walk
found:
  %pointer = insertvalue { ptr, i64 } zeroinitializer, ptr %node, 0
  %result = insertvalue { ptr, i64 } %pointer, i64 %at, 1
  ret { ptr, i64 } %result
shared:
  ret { ptr, i64 } zeroinitializer
}

define internal void @__vita_leaf_write_scalar(ptr %node, ptr %backing, i64 %at, i128 %data) {
entry:
  %packed = icmp ne ptr %backing, null
  %enabled = load i1, ptr @.vita.packed_tables
  %inline = and i1 %packed, %enabled
  br i1 %inline, label %write.inline, label %boxed
write.inline:
  %bits = trunc i128 %data to i64
  call void @__vita_packed_write_scalar(ptr %node, ptr %backing, i64 %at, i64 %bits)
  ret void
boxed:
  %cell = call ptr @__vita_cell_new(i128 %data, i1 false)
  br i1 %packed, label %override, label %dense
override:
  %detached = call ptr @__vita_packed_at(ptr %node, ptr %backing, i64 %at, i1 true)
  br label %replace
dense:
  %direct = call ptr @__vita_chunk_at(ptr %node, i64 %at)
  br label %replace
replace:
  %slot = phi ptr [ %detached, %override ], [ %direct, %dense ]
  %previous = load ptr, ptr %slot
  call void @__vita_cell_release(ptr %previous)
  store ptr %cell, ptr %slot
  ret void
}

; The right pointer is null for a dense leaf and points to the shared
; packed backing for a packed leaf. In a branch, it is the right child.
define internal ptr @__vita_node_right(ptr %node) {
entry:
  %slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 3
  %right = load ptr, ptr %slot
  ret ptr %right
}

; Small fresh record scalars are encoded in the otherwise empty cell
; pointer. Materializing a shared leaf changes its representation for every
; owner, preserving the identity of the selected field across shallow copies.
define internal i1 @__vita_inline_field(ptr %field) {
entry:
  %bits = ptrtoint ptr %field to i64
  %tagged = trunc i64 %bits to i1
  %enabled = load i1, ptr @.vita.inline_record_fields
  %inline = and i1 %enabled, %tagged
  ret i1 %inline
}

define internal i64 @__vita_inline_field_data(ptr %field) {
entry:
  %bits = ptrtoint ptr %field to i64
  %data = lshr i64 %bits, 1
  ret i64 %data
}

define internal ptr @__vita_materialize_slot(ptr %slot) {
entry:
  %old = load ptr, ptr %slot
  %tagged = call i1 @__vita_inline_field(ptr %old)
  br i1 %tagged, label %materialize, label %done
materialize:
  %data = call i64 @__vita_inline_field_data(ptr %old)
  %wide = zext i64 %data to i128
  %cell = call ptr @__vita_cell_new(i128 %wide, i1 false)
  store ptr %cell, ptr %slot
  br label %done
done:
  ret ptr %slot
}

define internal i128 @__vita_read_record_scalar(ptr %map, i64 %index) {
entry:
  %leaf = call { ptr, i64 } @__vita_array_find_leaf(ptr %map, i64 %index)
  %node = extractvalue { ptr, i64 } %leaf, 0
  %at = extractvalue { ptr, i64 } %leaf, 1
  %slot = call ptr @__vita_chunk_at(ptr %node, i64 %at)
  %field = load ptr, ptr %slot
  %inline = call i1 @__vita_inline_field(ptr %field)
  br i1 %inline, label %read.inline, label %read.cell
read.inline:
  %value = call i64 @__vita_inline_field_data(ptr %field)
  %wide = zext i64 %value to i128
  ret i128 %wide
read.cell:
  %address = getelementptr inbounds %vita.cell, ptr %field, i32 0, i32 1
  %data = load i128, ptr %address, align 8
  ret i128 %data
}

; A checked array index can never name a slot of a compact record. Keep
; the generic entry point for callers that walk aggregates without a type.
define internal ptr @__vita_index_at(ptr %map, i64 %index) alwaysinline {
entry:
  %slot = call ptr @__vita_array_slot(ptr %map, i64 %index, i1 false)
  ret ptr %slot
}

define internal ptr @__vita_array_at(ptr %map, i64 %index) {
entry:
  %slot = call ptr @__vita_array_slot(ptr %map, i64 %index, i1 true)
  ret ptr %slot
}

define internal ptr @__vita_array_slot(ptr %map, i64 %index, i1 %may.be.record) alwaysinline {
entry:
  %leaf = call { ptr, i64 } @__vita_array_find_leaf(ptr %map, i64 %index)
  %node = extractvalue { ptr, i64 } %leaf, 0
  %at = extractvalue { ptr, i64 } %leaf, 1
  %backing = call ptr @__vita_node_right(ptr %node)
  %packed = icmp ne ptr %backing, null
  br i1 %packed, label %materialize, label %dense
materialize:
  %ref = call ptr @__vita_packed_at(ptr %node, ptr %backing, i64 %at, i1 false)
  ret ptr %ref
dense:
  %slot = call ptr @__vita_chunk_at(ptr %node, i64 %at)
  br i1 %may.be.record, label %inspect, label %return.slot
inspect:
  %inline = call i1 @__vita_node_has_inline_fields(ptr %node)
  br i1 %inline, label %materialize.field, label %return.slot
materialize.field:
  call ptr @__vita_materialize_slot(ptr %slot)
  br label %return.slot
return.slot:
  ret ptr %slot
}

; Consume one owning map reference. A slot can surrender its ownership
; only when both the map and the entire path to the slot are private.
define internal ptr @__vita_project_owned_field(ptr %map, i64 %index) {
entry:
  %map.references = load i64, ptr %map
  %map.unique = call i1 @__vita_map_has_one_owner(i64 %map.references)
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %root = load ptr, ptr %root.slot
  %root.references = load i64, ptr %root
  %root.unique = call i1 @__vita_map_has_one_owner(i64 %root.references)
  %unique = and i1 %map.unique, %root.unique
  %left.slot = getelementptr inbounds %vita.node, ptr %root, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  %leaf = icmp eq ptr %left, null
  %right = call ptr @__vita_node_right(ptr %root)
  %dense = icmp eq ptr %right, null
  %dense.leaf = and i1 %leaf, %dense
  %move = and i1 %unique, %dense.leaf
  br i1 %move, label %transfer, label %retain
transfer:
  %raw.slot = call ptr @__vita_chunk_at(ptr %root, i64 %index)
  %owned.slot = call ptr @__vita_materialize_slot(ptr %raw.slot)
  %owned.child = load ptr, ptr %owned.slot
  store { ptr, i1 } zeroinitializer, ptr %owned.slot
  br label %done
retain:
  %shared.slot = call ptr @__vita_array_at(ptr %map, i64 %index)
  %shared.child = load ptr, ptr %shared.slot
  call void @__vita_cell_retain(ptr %shared.child)
  br label %done
done:
  %child = phi ptr [ %owned.child, %transfer ], [ %shared.child, %retain ]
  call void @__vita_array_release(ptr %map)
  ret ptr %child
}

; Rectangular operands need only one branch inspected at each dimension.
define internal i1 @__vita_array_same_shape(ptr %left, ptr %right, i64 %depth) {
entry:
  br label %compare
compare:
  %a = phi ptr [ %left, %entry ], [ %a.child, %descend ]
  %b = phi ptr [ %right, %entry ], [ %b.child, %descend ]
  %remaining = phi i64 [ %depth, %entry ], [ %next, %descend ]
  %a.length = call i64 @__vita_array_length(ptr %a)
  %b.length = call i64 @__vita_array_length(ptr %b)
  %same = icmp eq i64 %a.length, %b.length
  br i1 %same, label %matched, label %mismatch
matched:
  %last = icmp eq i64 %remaining, 1
  br i1 %last, label %success, label %inspect
inspect:
  %empty = icmp eq i64 %a.length, 0
  %next = sub i64 %remaining, 1
  br i1 %empty, label %compare.extent, label %descend
descend:
  %a.slot = call ptr @__vita_array_at(ptr %a, i64 0)
  %b.slot = call ptr @__vita_array_at(ptr %b, i64 0)
  %a.child = load ptr, ptr %a.slot
  %b.child = load ptr, ptr %b.slot
  br label %compare
compare.extent:
  %index = phi i64 [ 0, %inspect ], [ %following, %matched.extent ]
  %a.extent.slot = call ptr @__vita_empty_extent_at(ptr %a, i64 %index)
  %b.extent.slot = call ptr @__vita_empty_extent_at(ptr %b, i64 %index)
  %a.extent = load i64, ptr %a.extent.slot
  %b.extent = load i64, ptr %b.extent.slot
  %same.extent = icmp eq i64 %a.extent, %b.extent
  br i1 %same.extent, label %matched.extent, label %mismatch
matched.extent:
  %following = add i64 %index, 1
  %done = icmp eq i64 %following, %next
  br i1 %done, label %success, label %compare.extent
success:
  ret i1 true
mismatch:
  ret i1 false
}

define internal i1 @__vita_array_axis_length(ptr %map, i64 %axis, i64 %expected) {
entry:
  %actual = call i64 @__vita_array_extent(ptr %map, i64 %axis)
  %same = icmp eq i64 %actual, %expected
  ret i1 %same
}

define internal i64 @__vita_array_extent(ptr %map, i64 %axis) {
entry:
  br label %inspect
inspect:
  %current = phi ptr [ %map, %entry ], [ %child, %descend ]
  %remaining = phi i64 [ %axis, %entry ], [ %next, %descend ]
  %length = call i64 @__vita_array_length(ptr %current)
  %at.axis = icmp eq i64 %remaining, 0
  br i1 %at.axis, label %found, label %before.axis
before.axis:
  %empty = icmp eq i64 %length, 0
  %next = sub i64 %remaining, 1
  br i1 %empty, label %read.extent, label %descend
descend:
  %slot = call ptr @__vita_array_at(ptr %current, i64 0)
  %child = load ptr, ptr %slot
  br label %inspect
found:
  ret i64 %length
read.extent:
  %extent.slot = call ptr @__vita_empty_extent_at(ptr %current, i64 %next)
  %extent = load i64, ptr %extent.slot
  ret i64 %extent
}

; Keep the stride-four traversal visible to the caller so adjacent indexed
; reads can share branch and address calculations in numeric loops.
define internal i32 @__vita_array_read_i32(ptr %map, i64 %index) alwaysinline {
entry:
  %leaf = call { ptr, i64 } @__vita_array_find_leaf(ptr %map, i64 %index)
  %node = extractvalue { ptr, i64 } %leaf, 0
  %at = extractvalue { ptr, i64 } %leaf, 1
  %value = call i32 @__vita_leaf_read_i32(ptr %node, i64 %at)
  ret i32 %value
}

define internal i64 @__vita_array_read_i64(ptr %map, i64 %index) {
entry:
  %leaf = call { ptr, i64 } @__vita_array_find_leaf(ptr %map, i64 %index)
  %node = extractvalue { ptr, i64 } %leaf, 0
  %at = extractvalue { ptr, i64 } %leaf, 1
  %value = call i64 @__vita_leaf_read_i64(ptr %node, i64 %at)
  ret i64 %value
}

define internal ptr @__vita_leaf_contiguous_slots(ptr %node) {
entry:
  %backing = call ptr @__vita_node_right(ptr %node)
  %dense = icmp eq ptr %backing, null
  br i1 %dense, label %from.dense, label %from.packed
from.dense:
  %slots = call ptr @__vita_chunk_at(ptr %node, i64 0)
  ret ptr %slots
from.packed:
  %materialized = call ptr @__vita_packed_leaf_slots(ptr %node, ptr %backing)
  ret ptr %materialized
}

define internal i32 @__vita_leaf_read_i32(ptr %node, i64 %at) {
entry:
  %backing = call ptr @__vita_node_right(ptr %node)
  %packed = icmp ne ptr %backing, null
  br i1 %packed, label %from.packed, label %from.dense
from.packed:
  %packed.value = call i32 @__vita_packed_read_i32(ptr %node, ptr %backing, i64 %at)
  ret i32 %packed.value
from.dense:
  %slot = call ptr @__vita_chunk_at(ptr %node, i64 %at)
  %dense.value = call i32 @__vita_read_i32_slot(ptr %slot)
  ret i32 %dense.value
}

define internal i64 @__vita_leaf_read_i64(ptr %node, i64 %at) {
entry:
  %backing = call ptr @__vita_node_right(ptr %node)
  %packed = icmp ne ptr %backing, null
  br i1 %packed, label %from.packed, label %from.dense
from.packed:
  %packed.value = call i64 @__vita_packed_read(ptr %node, ptr %backing, i64 %at)
  ret i64 %packed.value
from.dense:
  %slot = call ptr @__vita_chunk_at(ptr %node, i64 %at)
  %field = load ptr, ptr %slot
  %inlined = call i1 @__vita_inline_field(ptr %field)
  br i1 %inlined, label %from.inline, label %from.cell
from.inline:
  %inline.value = call i64 @__vita_inline_field_data(ptr %field)
  ret i64 %inline.value
from.cell:
  %dense.value = call i64 @__vita_read_i64_slot(ptr %slot)
  ret i64 %dense.value
}

define internal void @__vita_release_map_entry({ ptr, i1 } %entry.value, ptr %pending) {
entry:
  %child = extractvalue { ptr, i1 } %entry.value, 0
  %nested = extractvalue { ptr, i1 } %entry.value, 1
  br i1 %nested, label %map, label %scalar
map:
  call void @__vita_map_schedule_release(ptr %child, ptr %pending)
  ret void
scalar:
  %inlined = call i1 @__vita_inline_field(ptr %child)
  br i1 %inlined, label %done, label %release.cell
release.cell:
  call void @__vita_cell_release(ptr %child)
  br label %done
done:
  ret void
}

; A dead record can leave an empty reusable allocation when both map and
; leaf ownership are exclusive. Entries are released at the original death
; point, including any independently held scalar or nested record references.
define internal void @__vita_record_recycle(ptr %map, ptr %cache, i64 %length) {
entry:
  %empty = icmp eq ptr %map, null
  br i1 %empty, label %done, label %check.map
check.map:
  %references = load i64, ptr %map
  %exclusive = call i1 @__vita_map_has_one_owner(i64 %references)
  %size = call i64 @__vita_map_header(ptr %map)
  %compatible = icmp eq i64 %size, %length
  %can.recycle = and i1 %exclusive, %compatible
  br i1 %can.recycle, label %check.leaf, label %release
check.leaf:
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %root = load ptr, ptr %root.slot
  %refs = load i64, ptr %root
  %private = call i1 @__vita_map_has_one_owner(i64 %refs)
  %left.slot = getelementptr inbounds %vita.node, ptr %root, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  %leaf = icmp eq ptr %left, null
  %right = call ptr @__vita_node_right(ptr %root)
  %dense = icmp eq ptr %right, null
  %dense.leaf = and i1 %leaf, %dense
  %reusable = and i1 %private, %dense.leaf
  br i1 %reusable, label %clear, label %release
release:
  call void @__vita_array_release(ptr %map)
  br label %done
clear:
  %pending = alloca ptr
  store ptr null, ptr %pending
  br label %test
test:
  %index = phi i64 [ 0, %clear ], [ %next, %element ]
  %finished = icmp eq i64 %index, %length
  br i1 %finished, label %keep, label %element
element:
  %slot = call ptr @__vita_chunk_at(ptr %root, i64 %index)
  %value = load { ptr, i1 }, ptr %slot
  store { ptr, i1 } zeroinitializer, ptr %slot
  call void @__vita_release_map_entry({ ptr, i1 } %value, ptr %pending)
  %next = add i64 %index, 1
  br label %test
keep:
  call void @__vita_drain_array_releases(ptr %pending)
  %size.slot = getelementptr inbounds %vita.node, ptr %root, i32 0, i32 1
  store i64 %length, ptr %size.slot
  %previous = load ptr, ptr %cache
  store ptr %map, ptr %cache
  call void @__vita_array_release(ptr %previous)
  br label %done
done:
  ret void
}

define internal void @__vita_node_release(ptr %node, ptr %pending) {
entry:
  %empty = icmp eq ptr %node, null
  br i1 %empty, label %done, label %release
release:
  %references = load i64, ptr %node
  %last = call i1 @__vita_map_has_one_owner(i64 %references)
  br i1 %last, label %destroy, label %decrement
decrement:
  %next = sub i64 %references, 1
  store i64 %next, ptr %node
  br label %done
destroy:
  %left.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  %leaf = icmp eq ptr %left, null
  br i1 %leaf, label %leaf.kind, label %branch
branch:
  %right.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 3
  %right = load ptr, ptr %right.slot
  call void @__vita_node_release(ptr %left, ptr %pending)
  call void @__vita_node_release(ptr %right, ptr %pending)
  br label %free
leaf.kind:
  %backing = call ptr @__vita_node_right(ptr %node)
  %packed = icmp ne ptr %backing, null
  br i1 %packed, label %packed.release, label %dense
packed.release:
  call void @__vita_packed_leaf_drop(ptr %node, ptr %backing)
  br label %free
dense:
  %length = call i64 @__vita_node_length(ptr %node)
  br label %test
test:
  %index = phi i64 [ 0, %dense ], [ %following, %element ]
  %finished = icmp eq i64 %index, %length
  br i1 %finished, label %free, label %element
element:
  %slot = call ptr @__vita_chunk_at(ptr %node, i64 %index)
  %entry.value = load { ptr, i1 }, ptr %slot
  call void @__vita_release_map_entry({ ptr, i1 } %entry.value, ptr %pending)
  %following = add i64 %index, 1
  br label %test
free:
  call void @__vita_map_free_component(ptr %node, i64 -24, i64 -24)
  br label %done
done:
  ret void
}

; Queue only maps whose last owner has released them. Their length slots can
; hold the worklist links because destruction only needs each map's root.
define internal void @__vita_map_schedule_release(ptr %map, ptr %pending) {
entry:
  %empty = icmp eq ptr %map, null
  br i1 %empty, label %done, label %release
release:
  %references = load i64, ptr %map
  %last = call i1 @__vita_map_has_one_owner(i64 %references)
  br i1 %last, label %enqueue, label %decrement
decrement:
  %next = sub i64 %references, 1
  store i64 %next, ptr %map
  br label %done
enqueue:
  %link = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 1
  %head = load ptr, ptr %pending
  store ptr %head, ptr %link
  store ptr %map, ptr %pending
  br label %done
done:
  ret void
}

define internal void @__vita_array_release(ptr %map) {
entry:
  %pending = alloca ptr
  store ptr null, ptr %pending
  call void @__vita_map_schedule_release(ptr %map, ptr %pending)
  call void @__vita_drain_array_releases(ptr %pending)
  ret void
}

define internal void @__vita_drain_array_releases(ptr %pending) {
entry:
  br label %drain
drain:
  %head = load ptr, ptr %pending
  %empty = icmp eq ptr %head, null
  br i1 %empty, label %done, label %destroy
destroy:
  %link = getelementptr inbounds %vita.map, ptr %head, i32 0, i32 1
  %next = load ptr, ptr %link
  store ptr %next, ptr %pending
  %root.slot = getelementptr inbounds %vita.map, ptr %head, i32 0, i32 2
  %root = load ptr, ptr %root.slot
  call void @__vita_node_release(ptr %root, ptr %pending)
  call void @__vita_map_free_component(ptr %head, i64 24, i64 0)
  br label %drain
done:
  ret void
}

; Keep the destination identity while sharing the new mapping. For enums the
; number of slots may change with the active variant. Array shapes already match.
define internal void @__vita_map_replace_contents(ptr %dest, ptr %source) {
entry:
  %dest.slot = getelementptr inbounds %vita.map, ptr %dest, i32 0, i32 2
  %source.slot = getelementptr inbounds %vita.map, ptr %source, i32 0, i32 2
  %old = load ptr, ptr %dest.slot
  %new = load ptr, ptr %source.slot
  %same = icmp eq ptr %old, %new
  br i1 %same, label %done, label %replace
replace:
  call void @__vita_cell_retain(ptr %new)
  %header = call i64 @__vita_map_header(ptr %source)
  call void @__vita_map_set_header(ptr %dest, i64 %header)
  store ptr %new, ptr %dest.slot
  %pending = alloca ptr
  store ptr null, ptr %pending
  call void @__vita_node_release(ptr %old, ptr %pending)
  call void @__vita_drain_array_releases(ptr %pending)
  br label %done
done:
  ret void
}

define internal ptr @__vita_chunk_slice(ptr %node, i64 %start, i64 %length) {
entry:
  %copy = call ptr @__vita_node_leaf(i64 %length)
  br label %test
test:
  %index = phi i64 [ 0, %entry ], [ %following, %store ]
  %finished = icmp eq i64 %index, %length
  br i1 %finished, label %done, label %element
element:
  %from.index = add i64 %start, %index
  %from.slot = call ptr @__vita_chunk_at(ptr %node, i64 %from.index)
  %inline = call i1 @__vita_node_has_inline_fields(ptr %node)
  br i1 %inline, label %materialize, label %read
materialize:
  call ptr @__vita_materialize_slot(ptr %from.slot)
  br label %read
read:
  %entry.value = load { ptr, i1 }, ptr %from.slot
  %child = extractvalue { ptr, i1 } %entry.value, 0
  %inline.enum = load i1, ptr @.vita.inline_enum_headers
  %empty = icmp eq ptr %child, null
  %skip = and i1 %inline.enum, %empty
  br i1 %skip, label %store, label %retain
retain:
  call void @__vita_cell_retain(ptr %child)
  br label %store
store:
  %to.slot = call ptr @__vita_chunk_at(ptr %copy, i64 %index)
  store { ptr, i1 } %entry.value, ptr %to.slot
  %following = add i64 %index, 1
  br label %test
done:
  ret ptr %copy
}

define internal ptr @__vita_node_slice(ptr %node, i64 %start, i64 %end) {
entry:
  %length = sub i64 %end, %start
  %available = call i64 @__vita_node_length(ptr %node)
  %whole = icmp eq i64 %length, %available
  br i1 %whole, label %retain, label %partial
retain:
  call void @__vita_cell_retain(ptr %node)
  ret ptr %node
partial:
  %left.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  %leaf = icmp eq ptr %left, null
  br i1 %leaf, label %leaf.kind, label %branch
leaf.kind:
  %backing = call ptr @__vita_node_right(ptr %node)
  %packed = icmp ne ptr %backing, null
  br i1 %packed, label %packed.slice, label %dense
packed.slice:
  %view = call ptr @__vita_packed_slice(ptr %node, ptr %backing, i64 %start, i64 %length)
  ret ptr %view
dense:
  %chunk = call ptr @__vita_chunk_slice(ptr %node, i64 %start, i64 %length)
  ret ptr %chunk
branch:
  %mid = call i64 @__vita_node_length(ptr %left)
  %only.left = icmp ule i64 %end, %mid
  br i1 %only.left, label %go.left, label %right
go.left:
  %first = call ptr @__vita_node_slice(ptr %left, i64 %start, i64 %end)
  ret ptr %first
right:
  %right.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 3
  %last = load ptr, ptr %right.slot
  %right.end = sub i64 %end, %mid
  %only.right = icmp uge i64 %start, %mid
  br i1 %only.right, label %go.right, label %split
go.right:
  %right.start = sub i64 %start, %mid
  %second = call ptr @__vita_node_slice(ptr %last, i64 %right.start, i64 %right.end)
  ret ptr %second
split:
  %new.left = call ptr @__vita_node_slice(ptr %left, i64 %start, i64 %mid)
  %new.right = call ptr @__vita_node_slice(ptr %last, i64 0, i64 %right.end)
  %joined = call ptr @__vita_node_create(i64 %length, ptr %new.left, ptr %new.right, i64 0)
  ret ptr %joined
}

define internal ptr @__vita_array_slice(ptr %map, i64 %start, i64 %end, i64 %trailing.rank) {
entry:
  %length = sub i64 %end, %start
  %empty = icmp eq i64 %length, 0
  br i1 %empty, label %make.empty, label %slice
slice:
  %slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %root = load ptr, ptr %slot
  %sliced = call ptr @__vita_node_slice(ptr %root, i64 %start, i64 %end)
  %result = call ptr @__vita_map_wrap(i64 %length, ptr %sliced)
  ret ptr %result
make.empty:
  %result.empty = call ptr @__vita_empty_array_new(i64 %trailing.rank)
  br label %test.extent
test.extent:
  %index = phi i64 [ 0, %make.empty ], [ %axis, %copy.extent ]
  %done = icmp eq i64 %index, %trailing.rank
  br i1 %done, label %return.empty, label %copy.extent
copy.extent:
  %axis = add i64 %index, 1
  %extent = call i64 @__vita_array_extent(ptr %map, i64 %axis)
  %extent.slot = call ptr @__vita_empty_extent_at(ptr %result.empty, i64 %index)
  store i64 %extent, ptr %extent.slot
  br label %test.extent
return.empty:
  ret ptr %result.empty
}

; A checked indexed write can only detach a nonempty map.
define internal ptr @__vita_map_unique(ptr %map) {
entry:
  %references = load i64, ptr %map
  %unique = call i1 @__vita_map_has_one_owner(i64 %references)
  br i1 %unique, label %reuse, label %detach
reuse:
  ret ptr %map
detach:
  %length = call i64 @__vita_array_length(ptr %map)
  %copy = call ptr @__vita_array_slice(ptr %map, i64 0, i64 %length, i64 0)
  call void @__vita_array_release(ptr %map)
  ret ptr %copy
}

define internal ptr @__vita_node_unique(ptr %node) {
entry:
  %references = load i64, ptr %node
  %unique = call i1 @__vita_map_has_one_owner(i64 %references)
  br i1 %unique, label %reuse, label %detach
reuse:
  ret ptr %node
detach:
  %length = call i64 @__vita_node_length(ptr %node)
  %left.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  %leaf = icmp eq ptr %left, null
  br i1 %leaf, label %leaf.kind, label %branch
leaf.kind:
  %backing = call ptr @__vita_node_right(ptr %node)
  %packed = icmp ne ptr %backing, null
  br i1 %packed, label %packed.clone, label %dense
packed.clone:
  %view = call ptr @__vita_packed_slice(ptr %node, ptr %backing, i64 0, i64 %length)
  br label %return
dense:
  %chunk = call ptr @__vita_chunk_slice(ptr %node, i64 0, i64 %length)
  br label %return
branch:
  %right.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 3
  %right = load ptr, ptr %right.slot
  call void @__vita_cell_retain(ptr %left)
  call void @__vita_cell_retain(ptr %right)
  %tree = call ptr @__vita_node_create(i64 %length, ptr %left, ptr %right, i64 0)
  br label %return
return:
  %copy = phi ptr [ %chunk, %dense ], [ %tree, %branch ], [ %view, %packed.clone ]
  %remaining = sub i64 %references, 1
  store i64 %remaining, ptr %node
  ret ptr %copy
}

define internal { ptr, i64 } @__vita_node_unique_leaf_at(ptr %node.slot, i64 %index) {
entry:
  br label %walk
walk:
  %current = phi ptr [ %node.slot, %entry ], [ %child, %branch ]
  %at = phi i64 [ %index, %entry ], [ %next, %branch ]
  %old = load ptr, ptr %current
  %node = call ptr @__vita_node_unique(ptr %old)
  store ptr %node, ptr %current
  %left.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  %leaf = icmp eq ptr %left, null
  br i1 %leaf, label %found, label %branch
branch:
  %length = call i64 @__vita_node_length(ptr %left)
  %in.left = icmp ult i64 %at, %length
  %right.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 3
  %rest = sub i64 %at, %length
  %child = select i1 %in.left, ptr %left.slot, ptr %right.slot
  %next = select i1 %in.left, i64 %at, i64 %rest
  br label %walk
found:
  %pointer = insertvalue { ptr, i64 } zeroinitializer, ptr %node, 0
  %result = insertvalue { ptr, i64 } %pointer, i64 %at, 1
  ret { ptr, i64 } %result
}

define internal ptr @__vita_node_unique_at(ptr %node.slot, i64 %index) {
entry:
  %leaf = call { ptr, i64 } @__vita_node_unique_leaf_at(ptr %node.slot, i64 %index)
  %node = extractvalue { ptr, i64 } %leaf, 0
  %at = extractvalue { ptr, i64 } %leaf, 1
  %backing = call ptr @__vita_node_right(ptr %node)
  %packed = icmp ne ptr %backing, null
  br i1 %packed, label %packed.override, label %dense
packed.override:
  %override = call ptr @__vita_packed_at(ptr %node, ptr %backing, i64 %at, i1 true)
  ret ptr %override
dense:
  %slot = call ptr @__vita_chunk_at(ptr %node, i64 %at)
  %inline = call i1 @__vita_node_has_inline_fields(ptr %node)
  br i1 %inline, label %materialize, label %return.slot
materialize:
  call ptr @__vita_materialize_slot(ptr %slot)
  br label %return.slot
return.slot:
  ret ptr %slot
}

; The caller has checked the index and materialized the RHS.
define internal ptr @__vita_map_write_scalar(ptr %map, i64 %index, i128 %data) {
entry:
  %updated = call ptr @__vita_map_unique(ptr %map)
  %root.slot = getelementptr inbounds %vita.map, ptr %updated, i32 0, i32 2
  %leaf = call { ptr, i64 } @__vita_node_unique_leaf_at(ptr %root.slot, i64 %index)
  %node = extractvalue { ptr, i64 } %leaf, 0
  %at = extractvalue { ptr, i64 } %leaf, 1
  %backing = call ptr @__vita_node_right(ptr %node)
  call void @__vita_leaf_write_scalar(ptr %node, ptr %backing, i64 %at, i128 %data)
  ret ptr %updated
}

define internal ptr @__vita_map_unique_at(ptr %map, i64 %index) {
entry:
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %slot = call ptr @__vita_node_unique_at(ptr %root.slot, i64 %index)
  ret ptr %slot
}
