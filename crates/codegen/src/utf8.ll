; Restrict the first continuation after E0, ED, F0 and F4 to exclude
; overlong encodings, surrogates and code points beyond U+10FFFF.
define internal { i8, i8 } @__vita_utf8_first_tail_bounds(i8 %first) {
entry:
  %e0 = icmp eq i8 %first, 224
  %ed = icmp eq i8 %first, 237
  %f0 = icmp eq i8 %first, 240
  %f4 = icmp eq i8 %first, 244
  %lower.non.e0 = select i1 %f0, i8 144, i8 128
  %lower = select i1 %e0, i8 160, i8 %lower.non.e0
  %upper.non.ed = select i1 %f4, i8 143, i8 191
  %upper = select i1 %ed, i8 159, i8 %upper.non.ed
  %lower.field = insertvalue { i8, i8 } poison, i8 %lower, 0
  %bounds = insertvalue { i8, i8 } %lower.field, i8 %upper, 1
  ret { i8, i8 } %bounds
}

define internal i1 @__vita_valid_utf8(ptr %input, i64 %length) {
entry:
  br label %next
next:
  %index = phi i64 [ 0, %entry ], [ %first.tail, %lead ], [ %advance, %continuation.done ]
  %end = icmp eq i64 %index, %length
  br i1 %end, label %valid, label %lead
lead:
  %first.addr = getelementptr inbounds i8, ptr %input, i64 %index
  %first = load i8, ptr %first.addr
  %first.tail = add i64 %index, 1
  %ascii = icmp ult i8 %first, 128
  br i1 %ascii, label %next, label %multibyte
multibyte:
  %low = icmp uge i8 %first, 194
  %high = icmp ule i8 %first, 244
  %legal = and i1 %low, %high
  %two = icmp ult i8 %first, 224
  %three = icmp ult i8 %first, 240
  %large.width = select i1 %three, i64 3, i64 4
  %width = select i1 %two, i64 2, i64 %large.width
  %remaining = sub i64 %length, %index
  %fits = icmp uge i64 %remaining, %width
  %complete = and i1 %fits, %legal
  br i1 %complete, label %limits, label %invalid
limits:
  %advance = add i64 %index, %width
  %bounds = call { i8, i8 } @__vita_utf8_first_tail_bounds(i8 %first)
  %lower = extractvalue { i8, i8 } %bounds, 0
  %upper = extractvalue { i8, i8 } %bounds, 1
  br label %continuation
continuation:
  %offset = phi i64 [ %first.tail, %limits ], [ %tail.next, %continuation.done ]
  %min = phi i8 [ %lower, %limits ], [ 128, %continuation.done ]
  %max = phi i8 [ %upper, %limits ], [ 191, %continuation.done ]
  %tail.addr = getelementptr inbounds i8, ptr %input, i64 %offset
  %tail = load i8, ptr %tail.addr
  %tail.low = icmp uge i8 %tail, %min
  %tail.high = icmp ule i8 %tail, %max
  %tail.valid = and i1 %tail.low, %tail.high
  br i1 %tail.valid, label %continuation.done, label %invalid
continuation.done:
  %tail.next = add i64 %offset, 1
  %character.done = icmp eq i64 %tail.next, %advance
  br i1 %character.done, label %next, label %continuation
valid:
  ret i1 true
invalid:
  ret i1 false
}

