pub(super) const PRINT_I128: &str = r#"
define internal void @__vita_print_i128(i128 %value) {
entry:
  %buffer = alloca [40 x i8]
  %negative = icmp slt i128 %value, 0
  %flipped = sub i128 0, %value
  %magnitude = select i1 %negative, i128 %flipped, i128 %value
  br label %digit
digit:
  %position = phi i64 [ 40, %entry ], [ %next, %digit ]
  %rest = phi i128 [ %magnitude, %entry ], [ %quotient, %digit ]
  %next = sub i64 %position, 1
  %quotient = udiv i128 %rest, 10
  %remainder = urem i128 %rest, 10
  %narrow = trunc i128 %remainder to i8
  %character = add i8 %narrow, 48
  %slot = getelementptr inbounds [40 x i8], ptr %buffer, i64 0, i64 %next
  store i8 %character, ptr %slot
  %more = icmp ne i128 %quotient, 0
  br i1 %more, label %digit, label %sign
sign:
  %minus.position = sub i64 %next, 1
  %start = select i1 %negative, i64 %minus.position, i64 %next
  %minus.slot = getelementptr inbounds [40 x i8], ptr %buffer, i64 0, i64 %minus.position
  br i1 %negative, label %minus, label %write
minus:
  store i8 45, ptr %minus.slot
  br label %write
write:
  %first = getelementptr inbounds [40 x i8], ptr %buffer, i64 0, i64 %start
  %length = sub i64 40, %start
  call void @__vita_stdout(ptr %first, i64 %length)
  ret void
}
"#;

pub(super) fn stdout_runtime(freestanding: bool) -> &'static str {
    if freestanding {
        r#"
define internal void @__vita_stdout(ptr %text, i64 %length) {
entry:
  call void @vita_platform_write(ptr %text, i64 %length)
  ret void
}
"#
    } else {
        r#"
@stdout = external global ptr
declare i64 @fwrite(ptr, i64, i64, ptr)

define internal void @__vita_stdout(ptr %text, i64 %length) {
entry:
  %stream = load ptr, ptr @stdout
  call i64 @fwrite(ptr %text, i64 1, i64 %length, ptr %stream)
  ret void
}
"#
    }
}

pub(super) const TEXT: &str = r#"
define internal void @__vita_print_str(i128 %value) {
entry:
  %ptr = inttoptr i128 %value to ptr
  %len.wide = lshr i128 %value, 64
  %tagged = trunc i128 %len.wide to i64
  %len = and i64 %tagged, 9223372036854775807
  call void @__vita_stdout(ptr %ptr, i64 %len)
  ret void
}
define internal i1 @__vita_str_eq(i128 %left, i128 %right) {
entry:
  %left.tagged = lshr i128 %left, 64
  %right.tagged = lshr i128 %right, 64
  %left.len = and i128 %left.tagged, 9223372036854775807
  %right.len = and i128 %right.tagged, 9223372036854775807
  %same.len = icmp eq i128 %left.len, %right.len
  br i1 %same.len, label %start, label %no
start:
  %left.ptr = inttoptr i128 %left to ptr
  %right.ptr = inttoptr i128 %right to ptr
  %len = trunc i128 %left.len to i64
  br label %more
more:
  %index = phi i64 [ 0, %start ], [ %next, %compare ]
  %at.end = icmp eq i64 %index, %len
  br i1 %at.end, label %yes, label %compare
compare:
  %left.position = getelementptr inbounds i8, ptr %left.ptr, i64 %index
  %right.position = getelementptr inbounds i8, ptr %right.ptr, i64 %index
  %left.byte = load i8, ptr %left.position
  %right.byte = load i8, ptr %right.position
  %same.byte = icmp eq i8 %left.byte, %right.byte
  %next = add i64 %index, 1
  br i1 %same.byte, label %more, label %no
yes:
  ret i1 true
no:
  ret i1 false
}
"#;

pub(super) const PRINT_CHAR: &str = r#"
define internal void @__vita_print_char(i32 %character) {
entry:
  %buffer = alloca [4 x i8]
  %ascii = icmp ult i32 %character, 128
  %two = icmp ult i32 %character, 2048
  %three = icmp ult i32 %character, 65536
  %long.len = select i1 %three, i64 3, i64 4
  %nonascii.len = select i1 %two, i64 2, i64 %long.len
  %length = select i1 %ascii, i64 1, i64 %nonascii.len
  %long.prefix = select i1 %three, i8 224, i8 240
  %nonascii.prefix = select i1 %two, i8 192, i8 %long.prefix
  %prefix = select i1 %ascii, i8 0, i8 %nonascii.prefix
  %last = sub i64 %length, 1
  br label %continuation
continuation:
  %index = phi i64 [ %last, %entry ], [ %previous, %tail ]
  %bits = phi i32 [ %character, %entry ], [ %upper, %tail ]
  %at.start = icmp eq i64 %index, 0
  br i1 %at.start, label %leading, label %tail
tail:
  %part = trunc i32 %bits to i8
  %low = and i8 %part, 63
  %continuation.byte = or i8 %low, 128
  %slot = getelementptr inbounds i8, ptr %buffer, i64 %index
  store i8 %continuation.byte, ptr %slot
  %previous = sub i64 %index, 1
  %upper = lshr i32 %bits, 6
  br label %continuation
leading:
  %first.bits = trunc i32 %bits to i8
  %first.byte = or i8 %first.bits, %prefix
  store i8 %first.byte, ptr %buffer
  call void @__vita_stdout(ptr %buffer, i64 %length)
  ret void
}
"#;

pub(super) fn scalar_float_type(scalar: vita_core::ir::Scalar) -> &'static str {
    match scalar {
        vita_core::ir::Scalar::Float(16) => "half",
        vita_core::ir::Scalar::BFloat16 => "bfloat",
        _ => float_type(scalar.bits()),
    }
}

pub(super) fn float_type(bits: u32) -> &'static str {
    match bits {
        32 => "float",
        64 => "double",
        128 => "fp128",
        _ => unreachable!("checked float width"),
    }
}

pub(super) const PRINT_FLOAT: &str = r#"
@.vita.f32.print = private unnamed_addr constant [5 x i8] c"%.8e\00"
@.vita.f64.print = private unnamed_addr constant [6 x i8] c"%.16e\00"

define internal double @__vita_float_normalize_nan(double %value) {
entry:
  %nan = fcmp uno double %value, %value
  %normalized = select i1 %nan, double 0x7FF8000000000000, double %value
  ret double %normalized
}

define internal void @__vita_print_f16(i16 %bits) {
entry:
  %value = bitcast i16 %bits to half
  %wide = fpext half %value to float
  %converted = bitcast float %wide to i32
  call void @__vita_print_f32(i32 %converted)
  ret void
}

define internal void @__vita_print_bf16(i16 %bits) {
entry:
  %value = bitcast i16 %bits to bfloat
  %wide = fpext bfloat %value to float
  %converted = bitcast float %wide to i32
  call void @__vita_print_f32(i32 %converted)
  ret void
}

define internal void @__vita_print_f32(i32 %bits) {
entry:
  %value = bitcast i32 %bits to float
  %wide = fpext float %value to double
  %printable = call double @__vita_float_normalize_nan(double %wide)
  call i32 (ptr, ...) @printf(ptr @.vita.f32.print, double %printable)
  ret void
}

define internal void @__vita_print_f64(i64 %bits) {
entry:
  %value = bitcast i64 %bits to double
  %printable = call double @__vita_float_normalize_nan(double %value)
  call i32 (ptr, ...) @printf(ptr @.vita.f64.print, double %printable)
  ret void
}
"#;
