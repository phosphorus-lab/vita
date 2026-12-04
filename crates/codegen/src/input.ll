@stdin = external global ptr
@.vita.input.eof = private unnamed_addr constant [12 x i8] c"end of input"
@.vita.input.io_error = private unnamed_addr constant [11 x i8] c"input error"
@.vita.input.utf8_error = private unnamed_addr constant [13 x i8] c"invalid UTF-8"

declare i64 @getline(ptr, ptr, ptr)
declare i32 @fgetc(ptr)
declare i32 @ungetc(i32, ptr)
declare i32 @ferror(ptr)
declare i32 @feof(ptr)
declare void @clearerr(ptr)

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

define internal i1 @__vita_input_valid_utf8(ptr %input, i64 %length) {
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

define internal ptr @__vita_read_character() {
entry:
  call i32 @fflush(ptr null)
  %stream = load ptr, ptr @stdin
  %character = call i32 @__vita_read_scalar(ptr %stream)
  %failed = icmp slt i32 %character, 0
  br i1 %failed, label %error, label %success
error:
  %error.result = call ptr @__vita_input_error(i32 %character)
  ret ptr %error.result
success:
  %value = zext i32 %character to i128
  %success.result = call ptr @__vita_input_result(i128 0, i128 %value, i1 false)
  ret ptr %success.result
}

define internal ptr @__vita_read_line() {
entry:
  %buffer.slot = alloca ptr
  %capacity.slot = alloca i64
  store ptr null, ptr %buffer.slot
  store i64 0, ptr %capacity.slot
  call i32 @fflush(ptr null)
  %stream = load ptr, ptr @stdin
  %read = call i64 @getline(ptr %buffer.slot, ptr %capacity.slot, ptr %stream)
  %buffer = load ptr, ptr %buffer.slot
  %stream.error = call i32 @ferror(ptr %stream)
  %no.io.error = icmp eq i32 %stream.error, 0
  %nonempty = icmp sgt i64 %read, 0
  %ok = and i1 %nonempty, %no.io.error
  br i1 %ok, label %check_lf, label %empty_or_error
empty_or_error:
  %eof = call i32 @feof(ptr %stream)
  %closed = icmp ne i32 %eof, 0
  %clean.eof = and i1 %closed, %no.io.error
  %status = select i1 %clean.eof, i32 -1, i32 -3
  br label %error
check_lf:
  %without.lf = sub i64 %read, 1
  %last.addr = getelementptr inbounds i8, ptr %buffer, i64 %without.lf
  %last = load i8, ptr %last.addr
  %lf = icmp eq i8 %last, 10
  %nonempty.prefix = icmp ne i64 %without.lf, 0
  %check.cr = and i1 %lf, %nonempty.prefix
  %trimmed.lf = select i1 %lf, i64 %without.lf, i64 %read
  br i1 %check.cr, label %check_cr, label %validate
check_cr:
  %without.cr = sub i64 %without.lf, 1
  %previous.addr = getelementptr inbounds i8, ptr %buffer, i64 %without.cr
  %previous = load i8, ptr %previous.addr
  %cr = icmp eq i8 %previous, 13
  %trimmed.cr = select i1 %cr, i64 %without.cr, i64 %without.lf
  br label %validate
validate:
  %length = phi i64 [ %trimmed.lf, %check_lf ], [ %trimmed.cr, %check_cr ]
  %utf8 = call i1 @__vita_input_valid_utf8(ptr %buffer, i64 %length)
  br i1 %utf8, label %success, label %error
success:
  %payload = call i128 @__vita_text_copy(ptr %buffer, i64 %length)
  call void @free(ptr %buffer)
  %line = call ptr @__vita_input_result(i128 0, i128 %payload, i1 true)
  ret ptr %line
error:
  %error.code = phi i32 [ %status, %empty_or_error ], [ -2, %validate ]
  call void @clearerr(ptr %stream)
  call void @free(ptr %buffer)
  %failure = call ptr @__vita_input_error(i32 %error.code)
  ret ptr %failure
}

define internal ptr @__vita_input_error(i32 %status) {
entry:
  %eof = icmp eq i32 %status, -1
  %invalid = icmp eq i32 %status, -2
  %non_eof.bytes = select i1 %invalid, ptr @.vita.input.utf8_error, ptr @.vita.input.io_error
  %non_eof.length = select i1 %invalid, i64 13, i64 11
  %bytes = select i1 %eof, ptr @.vita.input.eof, ptr %non_eof.bytes
  %length = select i1 %eof, i64 12, i64 %non_eof.length
  %payload = call i128 @__vita_text_copy(ptr %bytes, i64 %length)
  %result = call ptr @__vita_input_result(i128 1, i128 %payload, i1 true)
  ret ptr %result
}

define internal ptr @__vita_input_result(i128 %tag, i128 %payload, i1 %has.text) {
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

; Each successful scalar is nonnegative. The negative sentinels are EOF,
; malformed UTF-8 and an input error respectively.
define internal i32 @__vita_read_scalar(ptr %stream) {
entry:
  %first = call i32 @fgetc(ptr %stream)
  %failed = icmp slt i32 %first, 0
  br i1 %failed, label %first_failure, label %classify
first_failure:
  %initial.error = call i32 @ferror(ptr %stream)
  call void @clearerr(ptr %stream)
  %first.io_error = icmp ne i32 %initial.error, 0
  %first.status = select i1 %first.io_error, i32 -3, i32 -1
  ret i32 %first.status
classify:
  %ascii = icmp ult i32 %first, 128
  br i1 %ascii, label %single, label %check_lead
single:
  ret i32 %first
check_lead:
  %legal.low = icmp uge i32 %first, 194
  %legal.high = icmp ule i32 %first, 244
  %legal = and i1 %legal.low, %legal.high
  br i1 %legal, label %start, label %invalid
start:
  %two = icmp ult i32 %first, 224
  %three = icmp ult i32 %first, 240
  %long.tail = select i1 %three, i32 2, i32 3
  %tail.length = select i1 %two, i32 1, i32 %long.tail
  %long.mask = select i1 %three, i32 15, i32 7
  %mask = select i1 %two, i32 31, i32 %long.mask
  %leading.bits = and i32 %first, %mask
  %first.byte = trunc i32 %first to i8
  %bounds = call { i8, i8 } @__vita_utf8_first_tail_bounds(i8 %first.byte)
  %min = extractvalue { i8, i8 } %bounds, 0
  %max = extractvalue { i8, i8 } %bounds, 1
  br label %tail
tail:
  %remaining = phi i32 [ %tail.length, %start ], [ %remaining.next, %append ]
  %value = phi i32 [ %leading.bits, %start ], [ %value.next, %append ]
  %lower = phi i8 [ %min, %start ], [ 128, %append ]
  %upper = phi i8 [ %max, %start ], [ 191, %append ]
  %next = call i32 @fgetc(ptr %stream)
  %exhausted = icmp slt i32 %next, 0
  br i1 %exhausted, label %tail_failure, label %check_tail
tail_failure:
  %tail.error = call i32 @ferror(ptr %stream)
  call void @clearerr(ptr %stream)
  %tail.io_error = icmp ne i32 %tail.error, 0
  %tail.status = select i1 %tail.io_error, i32 -3, i32 -2
  ret i32 %tail.status
check_tail:
  %byte = trunc i32 %next to i8
  %valid.low = icmp uge i8 %byte, %lower
  %valid.high = icmp ule i8 %byte, %upper
  %valid = and i1 %valid.low, %valid.high
  br i1 %valid, label %append, label %restore
restore:
  ; One byte of pushback is guaranteed on this stream.
  call i32 @ungetc(i32 %next, ptr %stream)
  br label %invalid
invalid:
  ret i32 -2
append:
  %shifted = shl i32 %value, 6
  %bits = and i32 %next, 63
  %value.next = or i32 %shifted, %bits
  %remaining.next = sub i32 %remaining, 1
  %done = icmp eq i32 %remaining.next, 0
  br i1 %done, label %success, label %tail
success:
  ret i32 %value.next
}
