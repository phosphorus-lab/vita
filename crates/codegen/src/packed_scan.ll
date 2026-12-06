; A verified read-only scan can borrow uninterrupted bytes from a literal.
; Nonrepeat packed leaves cover at most 32 positions in the original backing.
define internal i64 @__vita_packed_occupied(ptr %entries) {
entry:
  %table = call ptr @__vita_packed_table(ptr %entries)
  %indexed = icmp ne ptr %table, null
  br i1 %indexed, label %bitmap, label %list
bitmap:
  %bits = load i64, ptr %table
  ret i64 %bits
list:
  %node = phi ptr [ %entries, %entry ], [ %next, %collect ]
  %mask = phi i64 [ 0, %entry ], [ %added, %collect ]
  %finished = icmp eq ptr %node, null
  br i1 %finished, label %done, label %collect
collect:
  %position = load i64, ptr %node
  %bit = shl i64 1, %position
  %added = or i64 %mask, %bit
  %link = getelementptr inbounds %vita.packed_entry, ptr %node, i32 0, i32 1
  %next = load ptr, ptr %link
  br label %list
done:
  ret i64 %mask
}

; Returns a start pointer, byte stride and available element count. A null
; pointer selects normal slot access. The caller caps the count at every leaf
; and at the source loop bound before advancing any of the participating maps.
define internal { ptr, i64, i64 } @__vita_packed_scan_span(ptr %node, i64 %at) {
entry:
  %length = call i64 @__vita_node_length(ptr %node)
  %rest = sub i64 %length, %at
  %backing = call ptr @__vita_node_right(ptr %node)
  %ordinary = icmp eq ptr %backing, null
  br i1 %ordinary, label %fallback, label %classify
classify:
  %slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 1
  %encoded = load ptr, ptr %slot
  %tagged = ptrtoint ptr %encoded to i64
  %raw = and i64 %tagged, -4
  %data = inttoptr i64 %raw to ptr
  %wide = trunc i64 %tagged to i1
  %stride = select i1 %wide, i64 8, i64 4
  %r = and i64 %tagged, 2
  %repeat = icmp ne i64 %r, 0
  %cache.slot = getelementptr inbounds %vita.packed_backing, ptr %backing, i32 0, i32 2
  %cache = load ptr, ptr %cache.slot
  %override.slot = call ptr @__vita_packed_override_slot(ptr %node)
  %overrides = load ptr, ptr %override.slot
  %clean.cache = icmp eq ptr %cache, null
  %clean.overrides = icmp eq ptr %overrides, null
  %pristine = and i1 %clean.cache, %clean.overrides
  br i1 %repeat, label %broadcast, label %literal
broadcast:
  br i1 %pristine, label %repeated, label %fallback
repeated:
  br label %ready
literal:
  %offset = call i64 @__vita_packed_offset(ptr %node, i64 %at)
  %byte = mul i64 %offset, %stride
  %first = getelementptr inbounds i8, ptr %data, i64 %byte
  br i1 %pristine, label %ready, label %prefix
prefix:
  %a = call i64 @__vita_packed_occupied(ptr %cache)
  %b = call i64 @__vita_packed_occupied(ptr %overrides)
  %both = or i64 %a, %b
  %pending = lshr i64 %both, %offset
  %distance = call i64 @llvm.cttz.i64(i64 %pending, i1 false)
  %at.entry = icmp eq i64 %distance, 0
  br i1 %at.entry, label %occupied, label %gap
occupied:
  ; Read a consecutive run of materialized positions through the normal
  ; slot helpers. A fully populated table can use the contiguous-slot loop.
  %gaps = xor i64 %pending, -1
  %occupied.length = call i64 @llvm.cttz.i64(i64 %gaps, i1 false)
  br label %ready
gap:
  br label %ready
fallback:
  br label %ready
ready:
  %pointer = phi ptr [ %data, %repeated ], [ %first, %literal ], [ %first, %gap ], [ null, %occupied ], [ null, %fallback ]
  %step = phi i64 [ 0, %repeated ], [ %stride, %literal ], [ %stride, %gap ], [ 0, %occupied ], [ 0, %fallback ]
  %count = phi i64 [ %rest, %repeated ], [ %rest, %literal ], [ %distance, %gap ], [ %occupied.length, %occupied ], [ %rest, %fallback ]
  %shorter = icmp ult i64 %count, %rest
  %span = select i1 %shorter, i64 %count, i64 %rest
  %p = insertvalue { ptr, i64, i64 } poison, ptr %pointer, 0
  %s = insertvalue { ptr, i64, i64 } %p, i64 %step, 1
  %result = insertvalue { ptr, i64, i64 } %s, i64 %span, 2
  ret { ptr, i64, i64 } %result
}
