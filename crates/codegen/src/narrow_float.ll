; IEEE binary16/bfloat16 conversion via their integer encodings. LLVM 18
; cannot legalize double -> bfloat on baseline AArch64. This lowering is
; independent of optional FP16/BF16 instructions and rounds directly,
; without an intermediate binary32 rounding.
declare i32 @llvm.ctlz.i32(i32, i1 immarg)

define internal i16 @__vita_f64_to_narrow(i64 %bits, i1 %brain) alwaysinline {
entry:
  %fraction.bits = select i1 %brain, i64 7, i64 10
  %min.exp = select i1 %brain, i64 897, i64 1009
  %max.exp = select i1 %brain, i64 1150, i64 1038
  %shift.normal = sub i64 52, %fraction.bits
  %infinity = select i1 %brain, i16 32640, i16 31744
  %sign.wide = lshr i64 %bits, 48
  %sign.masked = and i64 %sign.wide, 32768
  %sign = trunc i64 %sign.masked to i16
  %exp.wide = lshr i64 %bits, 52
  %exp = and i64 %exp.wide, 2047
  %fraction = and i64 %bits, 4503599627370495
  %nonfinite = icmp eq i64 %exp, 2047
  br i1 %nonfinite, label %special, label %finite
special:
  %nan = icmp ne i64 %fraction, 0
  %payload.wide = lshr i64 %fraction, %shift.normal
  %payload = trunc i64 %payload.wide to i16
  %quiet = select i1 %brain, i16 64, i16 512
  %quiet.payload = or i16 %payload, %quiet
  %special.fraction = select i1 %nan, i16 %quiet.payload, i16 0
  %special.magnitude = or i16 %infinity, %special.fraction
  %special.result = or i16 %sign, %special.magnitude
  ret i16 %special.result
finite:
  %overflow = icmp ugt i64 %exp, %max.exp
  br i1 %overflow, label %overflowed, label %classify
overflowed:
  %inf = or i16 %sign, %infinity
  ret i16 %inf
classify:
  %subnormal = icmp ult i64 %exp, %min.exp
  %delta = sub i64 %min.exp, %exp
  %adjust = select i1 %subnormal, i64 %delta, i64 0
  %shift = add i64 %shift.normal, %adjust
  %underflow = icmp ugt i64 %shift, 53
  br i1 %underflow, label %zero, label %round
zero:
  ret i16 %sign
round:
  ; All inputs here have a hidden leading bit. The shift is in [42,53].
  %significand = or i64 %fraction, 4503599627370496
  %retained = lshr i64 %significand, %shift
  %unit = shl i64 1, %shift
  %mask = sub i64 %unit, 1
  %remainder = and i64 %significand, %mask
  %midpoint = lshr i64 %unit, 1
  %above = icmp ugt i64 %remainder, %midpoint
  %tie = icmp eq i64 %remainder, %midpoint
  %parity = and i64 %retained, 1
  %odd = icmp ne i64 %parity, 0
  %tie.up = and i1 %tie, %odd
  %up = or i1 %above, %tie.up
  %increment = zext i1 %up to i64
  %rounded = add i64 %retained, %increment
  %biased.minus.one = sub i64 %exp, %min.exp
  %base = select i1 %subnormal, i64 0, i64 %biased.minus.one
  %exponent.bits = shl i64 %base, %fraction.bits
  ; The hidden bit and any rounding carry already occupy the exponent
  ; field. Adding rather than masking handles the subnormal/normal and
  ; finite/infinity boundaries.
  %encoded = add i64 %exponent.bits, %rounded
  %magnitude = trunc i64 %encoded to i16
  %result = or i16 %sign, %magnitude
  ret i16 %result
}

define internal i16 @__vita_f32_to_bf16(i32 %bits) alwaysinline {
entry:
  %absolute = and i32 %bits, 2147483647
  %nan = icmp ugt i32 %absolute, 2139095040
  %upper = lshr i32 %bits, 16
  %quiet.nan = or i32 %upper, 64
  %parity = and i32 %upper, 1
  %bias = add i32 %parity, 32767
  %rounded = add i32 %bits, %bias
  %nearest = lshr i32 %rounded, 16
  %selected = select i1 %nan, i32 %quiet.nan, i32 %nearest
  %result = trunc i32 %selected to i16
  ret i16 %result
}

define internal i32 @__vita_f16_to_f32(i16 %bits) alwaysinline {
entry:
  %wide = zext i16 %bits to i32
  %sign.short = and i32 %wide, 32768
  %sign = shl i32 %sign.short, 16
  %exp.wide = lshr i32 %wide, 10
  %exp = and i32 %exp.wide, 31
  %fraction = and i32 %wide, 1023
  %subnormal = icmp eq i32 %exp, 0
  br i1 %subnormal, label %tiny, label %normal
tiny:
  %zero = icmp eq i32 %fraction, 0
  br i1 %zero, label %empty, label %normalize
empty:
  ret i32 %sign
normalize:
  %leading = call i32 @llvm.ctlz.i32(i32 %fraction, i1 true)
  %top = sub i32 31, %leading
  %biased.tiny = add i32 %top, 103
  %exp.tiny = shl i32 %biased.tiny, 23
  %left = sub i32 23, %top
  %significand = shl i32 %fraction, %left
  %fraction.tiny = and i32 %significand, 8388607
  %magnitude.tiny = or i32 %exp.tiny, %fraction.tiny
  %result.tiny = or i32 %sign, %magnitude.tiny
  ret i32 %result.tiny
normal:
  %special = icmp eq i32 %exp, 31
  %biased.normal = add i32 %exp, 112
  %biased = select i1 %special, i32 255, i32 %biased.normal
  %exp.normal = shl i32 %biased, 23
  %fraction.normal = shl i32 %fraction, 13
  %magnitude.normal = or i32 %exp.normal, %fraction.normal
  %result.normal = or i32 %sign, %magnitude.normal
  ret i32 %result.normal
}
