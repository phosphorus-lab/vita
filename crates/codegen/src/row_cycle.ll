; A shared write on recursive data must preserve the acyclic ownership graph.
; Walk map identities once. The queue also records which marks to clear. Refcounts
; are positive and fit below the high bit on this 64-bit target. No Vita code or
; refcount operations run while this single-threaded traversal holds its marks.
%vita.map.visit = type { ptr, ptr }
define internal void @__vita_enqueue_unseen_map(ptr %map, ptr %tail) {
entry:
  %refs = load i64, ptr %map
  %seen = icmp slt i64 %refs, 0
  br i1 %seen, label %done, label %add
add:
  %marked = or i64 %refs, -9223372036854775808
  store i64 %marked, ptr %map
  %item = call ptr @__vita_map_alloc(i64 16)
  store ptr %map, ptr %item
  %next = getelementptr inbounds %vita.map.visit, ptr %item, i32 0, i32 1
  store ptr null, ptr %next
  %end = load ptr, ptr %tail
  store ptr %item, ptr %end
  store ptr %next, ptr %tail
  br label %done
done:
  ret void
}

; Recursion here follows only the balanced chunk tree of one map. Nested Vita
; values go on the queue, so language-level nesting never uses the host stack.
define internal void @__vita_enqueue_node_children(ptr %node, ptr %tail) {
entry:
  %empty = icmp eq ptr %node, null
  br i1 %empty, label %done, label %inspect
inspect:
  %left.slot = getelementptr inbounds %vita.node, ptr %node, i32 0, i32 2
  %left = load ptr, ptr %left.slot
  %right = call ptr @__vita_node_right(ptr %node)
  %branch = icmp ne ptr %left, null
  br i1 %branch, label %children, label %leaf
children:
  call void @__vita_enqueue_node_children(ptr %left, ptr %tail)
  call void @__vita_enqueue_node_children(ptr %right, ptr %tail)
  br label %done
leaf:
  %packed = icmp ne ptr %right, null
  br i1 %packed, label %done, label %dense
dense:
  %length = call i64 @__vita_node_length(ptr %node)
  br label %test
test:
  %i = phi i64 [ 0, %dense ], [ %next, %advance ]
  %end = icmp eq i64 %i, %length
  br i1 %end, label %done, label %inspect.slot
inspect.slot:
  %slot = call ptr @__vita_chunk_at(ptr %node, i64 %i)
  %value = load { ptr, i1 }, ptr %slot
  %nested = extractvalue { ptr, i1 } %value, 1
  br i1 %nested, label %visit, label %advance
visit:
  %map = extractvalue { ptr, i1 } %value, 0
  call void @__vita_enqueue_unseen_map(ptr %map, ptr %tail)
  br label %advance
advance:
  %next = add i64 %i, 1
  br label %test
done:
  ret void
}

define internal i1 @__vita_array_contains_map(ptr %source, ptr %dest) {
entry:
  %same = icmp eq ptr %source, %dest
  br i1 %same, label %self, label %start
self:
  ret i1 false
start:
  %head = alloca ptr
  %tail = alloca ptr
  store ptr %head, ptr %tail
  call void @__vita_enqueue_unseen_map(ptr %source, ptr %tail)
  %first = load ptr, ptr %head
  br label %walk
walk:
  %item = phi ptr [ %first, %start ], [ %next, %scan ]
  %map = load ptr, ptr %item
  %found = icmp eq ptr %map, %dest
  br i1 %found, label %finish, label %scan
scan:
  %root.slot = getelementptr inbounds %vita.map, ptr %map, i32 0, i32 2
  %root = load ptr, ptr %root.slot
  call void @__vita_enqueue_node_children(ptr %root, ptr %tail)
  %link = getelementptr inbounds %vita.map.visit, ptr %item, i32 0, i32 1
  %next = load ptr, ptr %link
  %end = icmp eq ptr %next, null
  br i1 %end, label %finish, label %walk
finish:
  br label %clear
clear:
  %visited = phi ptr [ %first, %finish ], [ %following, %clear ]
  %marked.map = load ptr, ptr %visited
  %refs = load i64, ptr %marked.map
  %restored = and i64 %refs, 9223372036854775807
  store i64 %restored, ptr %marked.map
  %next.slot = getelementptr inbounds %vita.map.visit, ptr %visited, i32 0, i32 1
  %following = load ptr, ptr %next.slot
  call void @free(ptr %visited)
  %cleared = icmp eq ptr %following, null
  br i1 %cleared, label %done, label %clear
done:
  ret i1 %found
}
