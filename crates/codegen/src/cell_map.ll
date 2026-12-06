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

define internal ptr @__vita_node_new(i64 %length, i1 %zeroed) {
entry:
  %leaf = icmp ule i64 %length, 32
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
  %left = call ptr @__vita_node_new(i64 %mid, i1 %zeroed)
  %right = call ptr @__vita_node_new(i64 %rest, i1 %zeroed)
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
  %root = getelementptr inbounds %vita.aggregate, ptr %map, i32 0, i32 1
  %map.length = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 1
  %map.root = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %leaf.length = getelementptr inbounds %vita.node, ptr %root, i32 0, i32 1
  %leaf.left = getelementptr inbounds %vita.node, ptr %root, i32 0, i32 2
  %leaf.right = getelementptr inbounds %vita.node, ptr %root, i32 0, i32 3
  store i64 4611686018427387905, ptr %map
  store i64 %length, ptr %map.length
  store ptr %root, ptr %map.root
  store i64 4611686018427387905, ptr %root
  store i64 %length, ptr %leaf.length
  store ptr null, ptr %leaf.left
  store ptr null, ptr %leaf.right
  ret ptr %map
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
  %mask = select i1 %enabled, i64 -4611686018427387905, i64 -1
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
  br i1 %embedded, label %shared, label %free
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
  %base = phi ptr [ %component, %entry ], [ %component, %test ], [ %allocation, %shared ]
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
  %root = call ptr @__vita_node_new(i64 %length, i1 false)
  %map = call ptr @__vita_map_wrap(i64 %length, ptr %root)
  ret ptr %map
}

; Repeat initialization can exit early. Null entries make every slot safe
; for normal array destruction as soon as the map has been allocated.
define internal ptr @__vita_array_zeroed(i64 %length) {
entry:
  %root = call ptr @__vita_node_new(i64 %length, i1 true)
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

define internal i64 @__vita_array_length(ptr %map) {
entry:
  %slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 1
  %length = load i64, ptr %slot
  ret i64 %length
}

define internal i64 @__vita_node_length(ptr %node) {
entry:
  %slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 1
  %length = load i64, ptr %slot
  ret i64 %length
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

; The right pointer is null for a dense leaf and points to the shared
; packed backing for a packed leaf. In a branch, it is the right child.
define internal ptr @__vita_node_right(ptr %node) {
entry:
  %slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 3
  %right = load ptr, ptr %slot
  ret ptr %right
}

define internal ptr @__vita_array_at(ptr %map, i64 %index) {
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
  ret ptr %slot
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

define internal i32 @__vita_array_read_i32(ptr %map, i64 %index) {
entry:
  %leaf = call { ptr, i64 } @__vita_array_find_leaf(ptr %map, i64 %index)
  %node = extractvalue { ptr, i64 } %leaf, 0
  %at = extractvalue { ptr, i64 } %leaf, 1
  %value = call i32 @__vita_leaf_read_i32(ptr %node, i64 %at)
  ret i32 %value
}

define internal i32 @__vita_leaf_read_i32(ptr %node, i64 %at) {
entry:
  %backing = call ptr @__vita_node_right(ptr %node)
  %packed = icmp ne ptr %backing, null
  br i1 %packed, label %from.packed, label %from.dense
from.packed:
  %packed.value = call i32 @__vita_packed_read(ptr %node, ptr %backing, i64 %at)
  ret i32 %packed.value
from.dense:
  %slot = call ptr @__vita_chunk_at(ptr %node, i64 %at)
  %dense.value = call i32 @__vita_read_i32_slot(ptr %slot)
  ret i32 %dense.value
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
  %index = phi i64 [ 0, %dense ], [ %following, %advance ]
  %finished = icmp eq i64 %index, %length
  br i1 %finished, label %free, label %element
element:
  %slot = call ptr @__vita_chunk_at(ptr %node, i64 %index)
  %entry.value = load { ptr, i1 }, ptr %slot
  %child = extractvalue { ptr, i1 } %entry.value, 0
  %nested = extractvalue { ptr, i1 } %entry.value, 1
  br i1 %nested, label %map, label %scalar
map:
  call void @__vita_map_schedule_release(ptr %child, ptr %pending)
  br label %advance
scalar:
  call void @__vita_cell_release(ptr %child)
  br label %advance
advance:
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
  %length = call i64 @__vita_array_length(ptr %source)
  %dest.length.slot = getelementptr inbounds %vita.map, ptr %dest, i32 0, i32 1
  store i64 %length, ptr %dest.length.slot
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
  %index = phi i64 [ 0, %entry ], [ %following, %element ]
  %finished = icmp eq i64 %index, %length
  br i1 %finished, label %done, label %element
element:
  %from.index = add i64 %start, %index
  %from.slot = call ptr @__vita_chunk_at(ptr %node, i64 %from.index)
  %entry.value = load { ptr, i1 }, ptr %from.slot
  %child = extractvalue { ptr, i1 } %entry.value, 0
  call void @__vita_cell_retain(ptr %child)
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

define internal ptr @__vita_node_unique_at(ptr %node.slot, i64 %index) {
entry:
  %old = load ptr, ptr %node.slot
  %node = call ptr @__vita_node_unique(ptr %old)
  store ptr %node, ptr %node.slot
  %left.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  %leaf = icmp eq ptr %left, null
  br i1 %leaf, label %leaf.kind, label %branch
leaf.kind:
  %backing = call ptr @__vita_node_right(ptr %node)
  %packed = icmp ne ptr %backing, null
  br i1 %packed, label %packed.override, label %dense
packed.override:
  %override = call ptr @__vita_packed_at(ptr %node, ptr %backing, i64 %index, i1 true)
  ret ptr %override
dense:
  %slot = call ptr @__vita_chunk_at(ptr %node, i64 %index)
  ret ptr %slot
branch:
  %length = call i64 @__vita_node_length(ptr %left)
  %in.left = icmp ult i64 %index, %length
  br i1 %in.left, label %go.left, label %go.right
go.left:
  %first = call ptr @__vita_node_unique_at(ptr %left.slot, i64 %index)
  ret ptr %first
go.right:
  %right.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 3
  %rest = sub i64 %index, %length
  %last = call ptr @__vita_node_unique_at(ptr %right.slot, i64 %rest)
  ret ptr %last
}

define internal ptr @__vita_map_unique_at(ptr %map, i64 %index) {
entry:
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %slot = call ptr @__vita_node_unique_at(ptr %root.slot, i64 %index)
  ret ptr %slot
}
