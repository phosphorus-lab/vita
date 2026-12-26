; Direct integer to binary16/bfloat16 conversion. Normalize the unsigned
; magnitude, round discarded bits to nearest/even, then encode the exponent
; and fraction. The source integer never passes through a larger float.
declare i128 @llvm.ctlz.i128(i128, i1 immarg)

define internal i16 @__vita_integer_to_narrow(i128 %magnitude, i1 %negative, i128 %fraction, i128 %bias) {
entry:
  %zero = icmp eq i128 %magnitude, 0
  br i1 %zero, label %empty, label %nonzero
empty:
  ret i16 0
nonzero:
  %leading = call i128 @llvm.ctlz.i128(i128 %magnitude, i1 true)
  %top = sub i128 127, %leading
  %large = icmp ugt i128 %top, %fraction
  %right = sub i128 %top, %fraction
  %shift = select i1 %large, i128 %right, i128 0
  %significand = lshr i128 %magnitude, %shift
  %retained = shl i128 %significand, %shift
  %remainder = sub i128 %magnitude, %retained
  %unit = shl i128 1, %shift
  %midpoint = lshr i128 %unit, 1
  %above = icmp ugt i128 %remainder, %midpoint
  %at = icmp eq i128 %remainder, %midpoint
  %odd.bit = and i128 %significand, 1
  %odd = icmp ne i128 %odd.bit, 0
  %tie.up = and i1 %at, %odd
  %would.up = or i1 %above, %tie.up
  %round.up = and i1 %large, %would.up
  %increment = zext i1 %round.up to i128
  %rounded = add i128 %significand, %increment
  %left = sub i128 %fraction, %top
  %left.shift = select i1 %large, i128 0, i128 %left
  %normalized = shl i128 %rounded, %left.shift
  %implicit = shl i128 1, %fraction
  %carry.limit = shl i128 %implicit, 1
  %carry = icmp eq i128 %normalized, %carry.limit
  %carry.bit = zext i1 %carry to i128
  %biased = add i128 %top, %bias
  %exponent = add i128 %biased, %carry.bit
  %fraction.mask = sub i128 %implicit, 1
  %fraction.bits = and i128 %normalized, %fraction.mask
  %twice.bias = shl i128 %bias, 1
  %infinity.exp = add i128 %twice.bias, 1
  %overflow = icmp uge i128 %exponent, %infinity.exp
  %encoded.exponent = shl i128 %exponent, %fraction
  %encoded = or i128 %encoded.exponent, %fraction.bits
  %infinity = shl i128 %infinity.exp, %fraction
  %positive = select i1 %overflow, i128 %infinity, i128 %encoded
  %magnitude.bits = trunc i128 %positive to i16
  %sign = select i1 %negative, i16 -32768, i16 0
  %result = or i16 %sign, %magnitude.bits
  ret i16 %result
}
