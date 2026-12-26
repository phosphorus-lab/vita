use std::fmt::Write;
use std::sync::OnceLock;

use vita_core::ir::{Binary, ExpressionKind, FloatMath, OctetOp, PrimitiveOp};

use super::{Emitter, Expression, FailureKind, Scalar, Span, scalars};

pub(super) fn emit_sqrt_declarations(output: &mut String, used: [bool; 3]) {
    for (enabled, bits) in used.into_iter().zip([32, 64, 128]) {
        if enabled {
            let (name, format) = sqrt_declaration(bits);
            writeln!(output, "declare {format} @{name}({format})").unwrap();
        }
    }
}

pub(super) fn emit_math_declarations(
    output: &mut String,
    used: &std::collections::BTreeSet<(FloatMath, u32)>,
) {
    for &(op, bits) in used {
        let (name, binary) = math_symbol(op, bits);
        let format = scalars::float_type(bits);
        let parameters = if binary {
            format!("{format}, {format}")
        } else {
            format.into()
        };
        writeln!(output, "declare {format} @{name}({parameters})").unwrap();
    }
}

fn math_symbol(op: FloatMath, bits: u32) -> (String, bool) {
    let (base, binary) = match op {
        FloatMath::Exp => ("exp", false),
        FloatMath::Ln => ("log", false),
        FloatMath::Log2 => ("log2", false),
        FloatMath::Log10 => ("log10", false),
        FloatMath::Sin => ("sin", false),
        FloatMath::Cos => ("cos", false),
        FloatMath::Tan => ("tan", false),
        FloatMath::Asin => ("asin", false),
        FloatMath::Acos => ("acos", false),
        FloatMath::Atan => ("atan", false),
        FloatMath::Sinh => ("sinh", false),
        FloatMath::Cosh => ("cosh", false),
        FloatMath::Tanh => ("tanh", false),
        FloatMath::Floor => ("floor", false),
        FloatMath::Ceil => ("ceil", false),
        FloatMath::Round => ("round", false),
        FloatMath::Trunc => ("trunc", false),
        FloatMath::Pow => ("pow", true),
        FloatMath::Atan2 => ("atan2", true),
        FloatMath::Hypot => ("hypot", true),
    };
    let suffix = if bits == 32 { "f" } else { "" };
    (format!("{base}{suffix}"), binary)
}

fn sqrt_declaration(bits: u32) -> (&'static str, &'static str) {
    let name = match bits {
        32 => "llvm.sqrt.f32",
        64 => "llvm.sqrt.f64",
        128 => "sqrtf128",
        _ => unreachable!("checked float width"),
    };
    (name, scalars::float_type(bits))
}

// Scalar representation tags shared with the bootstrap primitives.
fn kind(scalar: Scalar) -> u32 {
    match scalar {
        Scalar::Isize | Scalar::Integer { signed: true, .. } => 1,
        Scalar::Usize | Scalar::Integer { signed: false, .. } => 0,
        Scalar::Float(16) => 8,
        Scalar::BFloat16 => 9,
        Scalar::Float(32) => 2,
        Scalar::Float(64) => 3,
        Scalar::Float(128) => 4,
        Scalar::Bool => 5,
        Scalar::Char => 6,
        Scalar::Str => 7,
        Scalar::Octets => unreachable!("checked format/parse operand"),
        Scalar::Float(_) => unreachable!("checked float width"),
    }
}

pub(super) fn emit_runtime(output: &mut String, quad: bool) {
    static IR: OnceLock<String> = OnceLock::new();
    output.push_str(include_str!("primitive_abi.ll"));
    if quad {
        output.push_str(include_str!("primitive_quad_abi.ll"));
    } else {
        // No checked primitive in this module has a binary128 argument.
        output.push_str("\ndefine internal i128 @__vita_raw_parse_quad(ptr %text, ptr %end) {\n  unreachable\n}\ndefine internal i32 @__vita_raw_format_quad(ptr %out, i128 %bits) {\n  unreachable\n}\n");
    }
    output.push_str(super::host_services::hex_kernel());
    output.push_str(include_str!("hex_native.ll"));
    output.push_str(IR.get_or_init(|| crate::bootstrap::modules::PRIMITIVES.lower()));
}

impl Emitter<'_, '_> {
    fn float_to_integer(
        &mut self,
        value: &str,
        source: Scalar,
        target: Scalar,
        span: Span,
    ) -> String {
        let bits = target.bits();
        let wide = self.float_convert(value, source, Scalar::Float(64));
        let wide = self.value(format!("bitcast i64 {wide} to double"));
        let upper = 2f64.powi(bits as i32 - i32::from(target.signed()));
        let minimum = if target.signed() { -upper } else { 0.0 };
        let lower = minimum - 1.0;
        // LLVM fptosi/fptoui truncate toward zero. A source is valid when
        // it is strictly above minimum - 1 and below maximum + 1. If
        // binary64 cannot represent minimum - 1, minimum itself is the
        // next representable boundary, and the comparison is inclusive.
        let predicate = if lower == minimum { "oge" } else { "ogt" };
        let above = self.value(format!(
            "fcmp {predicate} double {wide}, 0x{:016X}",
            lower.to_bits()
        ));
        let below = self.value(format!(
            "fcmp olt double {wide}, 0x{:016X}",
            upper.to_bits()
        ));
        let valid = self.value(format!("and i1 {above}, {below}"));
        self.guard(&valid, FailureKind::Overflow, span);
        let instruction = if target.signed() { "fptosi" } else { "fptoui" };
        self.value(format!("{instruction} double {wide} to i{bits}"))
    }

    fn integer_conversion(
        &mut self,
        input: &str,
        source: Scalar,
        target: Scalar,
        span: Span,
    ) -> String {
        let from = source.bits();
        let to = target.bits();
        let (source_min, source_max) = source.bounds();
        let (target_min, target_max) = target.bounds();
        if source_min < target_min {
            let valid = self.value(format!("icmp sge i{from} {input}, {target_min}"));
            self.guard(&valid, FailureKind::Overflow, span);
        }
        if source_max > target_max {
            let cmp = if source.signed() { "sle" } else { "ule" };
            let valid = self.value(format!("icmp {cmp} i{from} {input}, {target_max}"));
            self.guard(&valid, FailureKind::Overflow, span);
        }
        match to.cmp(&from) {
            std::cmp::Ordering::Equal => input.to_owned(),
            std::cmp::Ordering::Less => self.value(format!("trunc i{from} {input} to i{to}")),
            std::cmp::Ordering::Greater => {
                let op = if source.signed() { "sext" } else { "zext" };
                self.value(format!("{op} i{from} {input} to i{to}"))
            }
        }
    }

    pub(super) fn primitive(
        &mut self,
        op: PrimitiveOp,
        args: &[Expression],
        expression: &Expression,
    ) -> Option<String> {
        if op == PrimitiveOp::ArrayRepeat {
            return self.array_repeat(&args[0], &args[1], expression);
        }
        let depth = self.temporaries.len();
        if matches!(op, PrimitiveOp::ByteLen | PrimitiveOp::ByteAt)
            && self.borrowable_text_slice(&args[0]).is_some()
        {
            let (data, size) = self.text_consumer_range(&args[0])?;
            let result = if op == PrimitiveOp::ByteAt {
                let index = self.expression(&args[1])?;
                self.text_byte_at(&data, &size, &index, expression.span)
            } else {
                size
            };
            self.release_temporaries(depth);
            self.temporaries.truncate(depth);
            return Some(result);
        }
        let mut values = Vec::with_capacity(args.len());
        for arg in args {
            // These consumers cannot return the descriptor or invoke user code
            // with it. The backing stays on this operation's cleanup stack.
            let value = if matches!(
                op,
                PrimitiveOp::TextSlice
                    | PrimitiveOp::TextCharSlice { .. }
                    | PrimitiveOp::TextCharAt
                    | PrimitiveOp::TextCharAtByte
                    | PrimitiveOp::TextCheckOffset
                    | PrimitiveOp::Contains
                    | PrimitiveOp::CharCount
            ) {
                self.text_consumer_operand(arg)?
            } else {
                let value = self.expression(arg)?;
                self.track_value(&value, &arg.ty);
                value
            };
            values.push(value);
        }
        if matches!(
            op,
            PrimitiveOp::Octets(OctetOp::Write) | PrimitiveOp::InitializeEmptyExtent(_)
        ) {
            // The first operand stays on the cleanup stack while evaluating
            // the other arguments. The operation takes ownership at the call.
            self.temporaries.remove(depth);
        }
        let result = match op {
            PrimitiveOp::Octets(op) => self.octet_operation(op, &values, expression.span),
            PrimitiveOp::Format => self.primitive_format(args, &values),
            PrimitiveOp::Parse(scalar) => self.primitive_parse(&values[0], scalar),
            PrimitiveOp::CheckedArithmetic(operation) => {
                let scalar = args[0].ty.scalar().unwrap();
                self.fallible_arithmetic(operation, &values[0], &values[1], scalar)
            }
            PrimitiveOp::FloatBitcast => values[0].clone(),
            PrimitiveOp::FloatConvert(target) => {
                let source = args[0].ty.scalar().unwrap();
                self.float_convert(&values[0], source, target)
            }
            PrimitiveOp::IntegerConvert(target) => {
                let source = args[0].ty.scalar().unwrap();
                if source.floating() {
                    self.float_to_integer(&values[0], source, target, expression.span)
                } else {
                    self.integer_conversion(&values[0], source, target, expression.span)
                }
            }

            PrimitiveOp::ArrayRepeat => unreachable!("array repeat operands are not eager"),
            PrimitiveOp::ArrayExtent(axis) => {
                let map = self.cell_pointer(&values[0]);
                self.value(format!(
                    "call i64 @__vita_array_extent(ptr {map}, i64 {axis})"
                ))
            }
            PrimitiveOp::InitializeEmptyExtent(axis) => {
                let map = self.cell_pointer(&values[0]);
                let length = self.value(format!("call i64 @__vita_array_length(ptr {map})"));
                let empty = self.value(format!("icmp eq i64 {length}, 0"));
                let set = self.fresh_label();
                let done = self.fresh_label();
                self.conditional(&empty, &set, &done);
                self.label(&set);
                let slot = self.value(format!(
                    "call ptr @__vita_empty_extent_at(ptr {map}, i64 {axis})"
                ));
                self.line(format!("store i64 {}, ptr {slot}", values[1]));
                self.branch(&done);
                self.label(&done);
                values[0].clone()
            }
            PrimitiveOp::Abs => {
                let scalar = args[0].ty.scalar().unwrap();
                self.primitive_abs(&values[0], scalar, expression.span)
            }
            PrimitiveOp::Min | PrimitiveOp::Max => {
                let scalar = args[0].ty.scalar().unwrap();
                let predicate = match (op, scalar.signed()) {
                    (PrimitiveOp::Min, true) => "slt",
                    (PrimitiveOp::Min, false) => "ult",
                    (PrimitiveOp::Max, true) => "sgt",
                    _ => "ugt",
                };
                let bits = scalar.bits();
                let (left, right) = (&values[0], &values[1]);
                let select_left = self.value(format!("icmp {predicate} i{bits} {left}, {right}"));
                self.value(format!(
                    "select i1 {select_left}, i{bits} {left}, i{bits} {right}"
                ))
            }
            PrimitiveOp::Sqrt => {
                let source = args[0].ty.scalar().unwrap();
                // A narrow square-root midpoint squared has at most
                // 2p+2 significant bits (p <= 11). Binary64 precision
                // distinguishes it from every different narrow input,
                // so the final narrowing cannot misround the root.
                let math_type = if source.narrow_float() {
                    Scalar::Float(64)
                } else {
                    source
                };
                let bits = math_type.bits();
                self.globals.primitive_sqrt[(bits.ilog2() - 5) as usize] = true;
                let (name, format) = sqrt_declaration(bits);
                let input = self.float_convert(&values[0], source, math_type);
                let value = self.value(format!("bitcast i{bits} {input} to {format}"));
                let root = self.value(format!("call {format} @{name}({format} {value})"));
                let result = self.value(format!("bitcast {format} {root} to i{bits}"));
                self.float_convert(&result, math_type, source)
            }
            PrimitiveOp::FloatMath(op) => {
                let source = args[0].ty.scalar().unwrap();
                let math_type = if source.narrow_float() {
                    Scalar::Float(64)
                } else {
                    source
                };
                let bits = math_type.bits();
                self.globals.primitive_math.insert((op, bits));
                let (name, _) = math_symbol(op, bits);
                let format = scalars::float_type(bits);
                let mut operands = Vec::with_capacity(values.len());
                for value in &values {
                    let input = self.float_convert(value, source, math_type);
                    let converted = self.value(format!("bitcast i{bits} {input} to {format}"));
                    operands.push(format!("{format} {converted}"));
                }
                let result = self.value(format!("call {format} @{name}({})", operands.join(", ")));
                let result = self.value(format!("bitcast {format} {result} to i{bits}"));
                self.float_convert(&result, math_type, source)
            }
            PrimitiveOp::IsNan | PrimitiveOp::IsFinite => {
                let bits = args[0].ty.scalar().unwrap().bits();
                let magnitude = (1u128 << (bits - 1)) - 1;
                let mantissa = match args[0].ty.scalar().unwrap() {
                    Scalar::Float(16) => 10,
                    Scalar::BFloat16 => 7,
                    Scalar::Float(32) => 23,
                    Scalar::Float(64) => 52,
                    Scalar::Float(128) => 112,
                    _ => unreachable!("checked float width"),
                };
                let infinity = magnitude & !((1u128 << mantissa) - 1);
                let predicate = if op == PrimitiveOp::IsNan {
                    "ugt"
                } else {
                    "ult"
                };
                let value = self.value(format!("and i{bits} {}, {magnitude}", values[0]));
                self.value(format!("icmp {predicate} i{bits} {value}, {infinity}"))
            }
            PrimitiveOp::CharFromAscii => {
                let byte = &values[0];
                let ascii = self.value(format!("icmp ult i64 {byte}, 128"));
                self.guard(&ascii, FailureKind::InvalidAscii, expression.span);
                self.value(format!("trunc i64 {byte} to i32"))
            }
            PrimitiveOp::CharFromScalar => {
                let value = &values[0];
                let in_range = self.value(format!("icmp ule i64 {value}, 1114111"));
                let surrogate = self.value(format!("sub i64 {value}, 55296"));
                let not_surrogate = self.value(format!("icmp uge i64 {surrogate}, 2048"));
                let valid = self.value(format!("and i1 {in_range}, {not_surrogate}"));
                self.guard(&valid, FailureKind::InvalidUnicodeScalar, expression.span);
                self.value(format!("trunc i64 {value} to i32"))
            }
            PrimitiveOp::CharUtf8Width => {
                let mut width = "1".to_owned();
                for (threshold, bytes) in [(128, 2), (2048, 3), (65536, 4)] {
                    let above = self.value(format!("icmp uge i32 {}, {threshold}", values[0]));
                    width = self.value(format!("select i1 {above}, i64 {bytes}, i64 {width}"));
                }
                width
            }
            PrimitiveOp::TextCharAt | PrimitiveOp::TextCharAtByte => {
                let function = if op == PrimitiveOp::TextCharAtByte {
                    "char_at_byte"
                } else {
                    "char_at"
                };
                self.use_primitive_runtime();
                let (address, descriptor) = self.split_primitive(&values[0]);
                let count = self.value(format!("and i64 {descriptor}, {}", i64::MAX));
                let scalar = self.value(format!(
                    "call i64 @__vita_rt_primitives_{function}(i64 {address}, i64 {count}, i64 {})",
                    values[1]
                ));
                let valid = self.value(format!("icmp ult i64 {scalar}, 1114112"));
                self.guard(&valid, FailureKind::Bounds, expression.span);
                self.value(format!("trunc i64 {scalar} to i32"))
            }
            PrimitiveOp::TextSlice | PrimitiveOp::TextCharSlice { .. } => {
                let (base, length) = self.text_descriptor_parts(&values[0]);
                let (data, bytes) = self.checked_text_range(
                    op,
                    &base,
                    &length,
                    &values[1],
                    &values[2],
                    expression.span,
                );
                self.value(format!(
                    "call i128 @__vita_text_slice_owned(i128 {}, ptr {data}, i64 {bytes}, i64 {length})",
                    values[0]
                ))
            }
            PrimitiveOp::TextReplace => {
                self.use_primitive_runtime();
                let (source, count) = self.split_primitive(&values[0]);
                let (pattern, width) = self.split_primitive(&values[1]);
                let (replacement, size) = self.split_primitive(&values[2]);
                let count = self.value(format!("and i64 {count}, {}", i64::MAX));
                let width = self.value(format!("and i64 {width}, {}", i64::MAX));
                let size = self.value(format!("and i64 {size}, {}", i64::MAX));
                let result = self.value(format!(
                    "call i128 @__vita_rt_primitives_replace(i64 {source}, i64 {count}, i64 {pattern}, i64 {width}, i64 {replacement}, i64 {size})"
                ));
                self.value(format!(
                    "call i128 @__vita_text_replacement(i128 {result}, i128 {}, i64 {source}, i64 {count})",
                    values[0]
                ))
            }
            PrimitiveOp::TextCheckOffset => {
                let (_, high) = self.split_primitive(&values[0]);
                let length = self.value(format!("and i64 {high}, {}", i64::MAX));
                let offset = &values[1];
                let valid = self.value(format!("icmp ule i64 {offset}, {length}"));
                self.guard(&valid, FailureKind::InvalidSearchOffset, expression.span);
                offset.clone()
            }
            PrimitiveOp::IsAsciiDigit => {
                let offset = self.value(format!("sub i32 {}, 48", values[0]));
                self.value(format!("icmp ult i32 {offset}, 10"))
            }
            PrimitiveOp::IsWhitespace => {
                self.use_primitive_runtime();
                let scalar = self.value(format!("zext i32 {} to i64", values[0]));
                self.value(format!(
                    "call i1 @__vita_rt_primitives_whitespace(i64 {scalar})"
                ))
            }
            PrimitiveOp::ByteAt => {
                let (data, size) = self.text_descriptor_parts(&values[0]);
                self.text_byte_at(&data, &size, &values[1], expression.span)
            }
            PrimitiveOp::NormalizeHex => {
                self.use_primitive_runtime();
                let (address, descriptor) = self.split_primitive(&values[0]);
                let length = self.value(format!("and i64 {descriptor}, {}", i64::MAX));
                self.value(format!(
                    "call i128 @__vita_bytes_normalize(i64 {address}, i64 {length})"
                ))
            }
            PrimitiveOp::ByteLen => {
                let (_, high) = self.split_primitive(&values[0]);
                self.value(format!("and i64 {high}, {}", i64::MAX))
            }
            PrimitiveOp::CharCount => {
                self.use_primitive_runtime();
                let (low, high) = self.split_primitive(&values[0]);
                self.value(format!(
                    "call i64 @__vita_rt_primitives_char_count(i64 {low}, i64 {high})"
                ))
            }
            PrimitiveOp::Lower | PrimitiveOp::Upper => {
                self.use_primitive_runtime();
                self.globals.unicode_case = true;
                let (source, descriptor) = self.split_primitive(&values[0]);
                let count = self.value(format!("and i64 {descriptor}, {}", i64::MAX));
                let upper = op == PrimitiveOp::Upper;
                let result = self.value(format!(
                    "call i128 @__vita_rt_unicode_case_convert(i64 {source}, i64 {count}, i1 {upper})"
                ));
                self.value(format!(
                    "call i128 @__vita_text_replacement(i128 {result}, i128 {}, i64 {source}, i64 {count})",
                    values[0]
                ))
            }
            PrimitiveOp::Trim => {
                self.use_primitive_runtime();
                let (low, high) = self.split_primitive(&values[0]);
                self.value(format!(
                    "call i128 @__vita_rt_primitives_trim(i64 {low}, i64 {high})"
                ))
            }
            PrimitiveOp::Contains => {
                self.use_primitive_runtime();
                let (left, left_len) = self.split_primitive(&values[0]);
                let (right, right_len) = self.split_primitive(&values[1]);
                self.value(format!(
                    "call i1 @__vita_rt_primitives_contains(i64 {left}, i64 {left_len}, i64 {right}, i64 {right_len})"
                ))
            }
        };
        self.release_temporaries(depth);
        self.temporaries.truncate(depth);
        Some(result)
    }

    fn text_descriptor_parts(&mut self, value: &str) -> (String, String) {
        let (address, high) = self.split_primitive(value);
        let data = self.value(format!("inttoptr i64 {address} to ptr"));
        let length = self.value(format!("and i64 {high}, {}", i64::MAX));
        (data, length)
    }

    fn text_byte_at(&mut self, data: &str, size: &str, index: &str, span: Span) -> String {
        let valid = self.value(format!("icmp ult i64 {index}, {size}"));
        self.guard(&valid, FailureKind::Bounds, span);
        let ptr = self.value(format!("getelementptr i8, ptr {data}, i64 {index}"));
        let byte = self.value(format!("load i8, ptr {ptr}"));
        self.value(format!("zext i8 {byte} to i64"))
    }

    fn checked_text_range(
        &mut self,
        op: PrimitiveOp,
        base: &str,
        length: &str,
        from: &str,
        to: &str,
        span: Span,
    ) -> (String, String) {
        self.globals.text_storage = true;
        let ordered = self.value(format!("icmp ule i64 {from}, {to}"));
        if let PrimitiveOp::TextCharSlice { inclusive } = op {
            self.use_primitive_runtime();
            let to = if inclusive {
                // A scalar index is always below the UTF-8 byte length. This also
                // establishes that converting the endpoint cannot wrap.
                let below = self.value(format!("icmp ult i64 {to}, {length}"));
                let valid = self.value(format!("and i1 {ordered}, {below}"));
                self.guard(&valid, FailureKind::Bounds, span);
                self.value(format!("add nuw i64 {to}, 1"))
            } else {
                self.guard(&ordered, FailureKind::Bounds, span);
                to.to_owned()
            };
            let address = self.value(format!("ptrtoint ptr {base} to i64"));
            let start = self.value(format!("call i64 @__vita_rt_primitives_char_offset(i64 {address}, i64 {length}, i64 0, i64 {from})"));
            let steps = self.value(format!("sub i64 {to}, {from}"));
            let end = self.value(format!("call i64 @__vita_rt_primitives_char_offset(i64 {address}, i64 {length}, i64 {start}, i64 {steps})"));
            let valid = self.value(format!("icmp ule i64 {end}, {length}"));
            self.guard(&valid, FailureKind::Bounds, span);
            let data = self.value(format!("getelementptr i8, ptr {base}, i64 {start}"));
            let bytes = self.value(format!("sub i64 {end}, {start}"));
            return (data, bytes);
        }
        let bounded = self.value(format!("icmp ule i64 {to}, {length}"));
        let valid = self.value(format!("and i1 {ordered}, {bounded}"));
        self.guard(&valid, FailureKind::InvalidUtf8Slice, span);
        let start = self.value(format!(
            "call i1 @__vita_text_boundary(ptr {base}, i64 {length}, i64 {from})"
        ));
        let end = self.value(format!(
            "call i1 @__vita_text_boundary(ptr {base}, i64 {length}, i64 {to})"
        ));
        let valid = self.value(format!("and i1 {start}, {end}"));
        self.guard(&valid, FailureKind::InvalidUtf8Slice, span);
        let data = self.value(format!("getelementptr i8, ptr {base}, i64 {from}"));
        let bytes = self.value(format!("sub i64 {to}, {from}"));
        (data, bytes)
    }

    fn borrowable_text_slice<'a>(
        &self,
        operand: &'a Expression,
    ) -> Option<(PrimitiveOp, &'a [Expression])> {
        if self.globals.native_proofs
            && let ExpressionKind::Primitive {
                op: op @ (PrimitiveOp::TextSlice | PrimitiveOp::TextCharSlice { .. }),
                args,
            } = &operand.kind
        {
            Some((*op, args))
        } else {
            None
        }
    }

    fn text_consumer_range(&mut self, operand: &Expression) -> Option<(String, String)> {
        if let Some((op, args)) = self.borrowable_text_slice(operand) {
            let [text, from, to] = args else {
                unreachable!("checked text slice operands")
            };
            // Hold the evaluated backing on the caller's cleanup stack. Each
            // range is checked before evaluating the next range or byte index.
            let (base, length) = self.text_consumer_range(text)?;
            let from = self.expression(from)?;
            let to = self.expression(to)?;
            Some(self.checked_text_range(op, &base, &length, &from, &to, operand.span))
        } else {
            let value = self.expression(operand)?;
            self.track_value(&value, &operand.ty);
            Some(self.text_descriptor_parts(&value))
        }
    }

    pub(super) fn text_consumer_operand(&mut self, operand: &Expression) -> Option<String> {
        if self.borrowable_text_slice(operand).is_some() {
            let (data, bytes) = self.text_consumer_range(operand)?;
            let address = self.value(format!("ptrtoint ptr {data} to i128"));
            let bytes = self.value(format!("zext i64 {bytes} to i128"));
            let high = self.value(format!("shl i128 {bytes}, 64"));
            Some(self.value(format!("or i128 {address}, {high}")))
        } else {
            let value = self.expression(operand)?;
            self.track_value(&value, &operand.ty);
            Some(value)
        }
    }

    fn array_repeat(
        &mut self,
        count: &Expression,
        seed: &Expression,
        expression: &Expression,
    ) -> Option<String> {
        let span = expression.span;
        let row = self.written_row(&expression.ty, span);
        let length = self.expression(count)?;
        self.globals.cell_arrays = true;
        let valid = self.value(format!("icmp ule i64 {length}, {}", i64::MAX / 16));
        self.guard(&valid, FailureKind::Allocation, span);

        if row.is_none()
            && let Some((scalar, bits)) = super::packed_literal(seed)
            && let Some(width) = self.packed_read_width(scalar)
        {
            // Each leaf owns distinct identities and reads the same literal bytes.
            return Some(self.build_packed_array(width, vec![bits; 32], &length, true));
        }

        let empty = self.fresh_label();
        let create = self.fresh_label();
        let body = self.fresh_label();
        let done = self.fresh_label();
        let is_empty = self.value(format!("icmp eq i64 {length}, 0"));
        self.conditional(&is_empty, &empty, &create);

        self.label(&empty);
        let empty_array = self.empty_array(&seed.ty);
        self.branch(&done);

        self.label(&create);
        let array = if row == Some(super::row_layout::Leaves::Long) {
            self.value(format!("call ptr @__vita_row_new(i64 {length}, i1 true)"))
        } else {
            self.value(format!("call ptr @__vita_array_zeroed(i64 {length})"))
        };
        let index_slot = self.primitive_slot("i64".to_owned());
        self.line(format!("store i64 0, ptr {index_slot}"));
        self.branch(&body);

        self.label(&body);
        let index = self.value(format!("load i64, ptr {index_slot}"));
        let temporary_depth = self.temporaries.len();
        self.track_map(&array);
        let element = self.expression(seed);
        self.temporaries.truncate(temporary_depth);
        let seed_terminates = element.is_none();
        let mut incoming = format!("[ {empty_array}, %{empty} ]");
        if let Some(element) = element {
            let pointer = self.cell_pointer(&element);
            let slot = self.value(format!(
                "call ptr @__vita_array_at(ptr {array}, i64 {index})"
            ));
            let tag = super::is_cell_map(&seed.ty);
            let reference = self.wrap_cell(&pointer);
            let entry = self.value(format!(
                "insertvalue {{ ptr, i1 }} {reference}, i1 {tag}, 1"
            ));
            self.line(format!("store {{ ptr, i1 }} {entry}, ptr {slot}"));

            // The first element is now initialized even on the first iteration.
            let depth = seed.ty.dynamic_shape_depth();
            if depth != 0 {
                let first = self.map_field_cell(&array, 0);
                self.check_array_shape(&first, &pointer, depth, seed.span);
            }
            let next = self.value(format!("add nuw i64 {index}, 1"));
            self.line(format!("store i64 {next}, ptr {index_slot}"));
            let complete = self.value(format!("icmp eq i64 {next}, {length}"));
            write!(incoming, ", [ {array}, %{} ]", self.current_label).unwrap();
            self.conditional(&complete, &done, &body);
        }

        self.label(&done);
        if matches!(count.kind, ExpressionKind::Integer(count) if count > 0) && seed_terminates {
            self.line("unreachable");
            self.terminated = true;
            return None;
        }
        let array = self.value(format!("phi ptr {incoming}"));
        Some(self.wrap_cell(&array))
    }

    fn use_primitive_runtime(&mut self) {
        assert!(
            !self.globals.freestanding,
            "primitive requires hosted runtime"
        );
        self.globals.primitive_runtime = true;
        self.globals.text_storage = true;
    }

    pub(super) fn primitive_slot(&mut self, layout: String) -> String {
        let index = self.primitive_slots.len();
        self.primitive_slots.push(layout);
        format!("%primitive.slot.{index}")
    }

    pub(super) fn split_primitive(&mut self, value: &str) -> (String, String) {
        let low = self.value(format!("trunc i128 {value} to i64"));
        let wide = self.value(format!("lshr i128 {value}, 64"));
        let high = self.value(format!("trunc i128 {wide} to i64"));
        (low, high)
    }

    fn primitive_abs(&mut self, value: &str, scalar: Scalar, span: Span) -> String {
        let bits = scalar.bits();
        let sign = 1u128 << (bits - 1);
        if scalar.floating() {
            return self.value(format!("and i{bits} {value}, {}", sign - 1));
        }
        if !scalar.signed() {
            return value.to_owned();
        }
        let valid = self.value(format!("icmp ne i{bits} {value}, {sign}"));
        self.guard(&valid, FailureKind::Overflow, span);
        let negative = self.value(format!("icmp slt i{bits} {value}, 0"));
        let flipped = self.value(format!("sub i{bits} 0, {value}"));
        self.value(format!(
            "select i1 {negative}, i{bits} {flipped}, i{bits} {value}"
        ))
    }

    fn primitive_parse(&mut self, text: &str, scalar: Scalar) -> String {
        self.use_primitive_runtime();
        self.globals.primitive_quad |= scalar == Scalar::Float(128);
        let (low, high) = self.split_primitive(text);
        let slot = self.primitive_slot("i128".into());
        let bits = scalar.bits();
        let address = self.value(format!("ptrtoint ptr {slot} to i64"));
        let success = self.value(format!(
            "call i1 @__vita_rt_primitives_parse(i64 {low}, i64 {high}, i64 {}, i64 {bits}, i64 {address})",
            kind(scalar)
        ));
        let parsed = self.value(format!("load i128, ptr {slot}, align 16"));
        let parsed = if bits == 128 {
            parsed
        } else {
            // A scalar cell stores zero-extended bits regardless of its signedness.
            self.value(format!("and i128 {parsed}, {}", (1u128 << bits) - 1))
        };
        let failed = self.value(format!("xor i1 {success}, true"));
        let error = self.static_error_descriptor("invalid input");
        self.scalar_result(&failed, &parsed, &error)
    }

    fn fallible_arithmetic(
        &mut self,
        operation: Binary,
        left: &str,
        right: &str,
        scalar: Scalar,
    ) -> String {
        let overflow_error = self.static_error_descriptor(FailureKind::Overflow.message());
        let bits = scalar.bits();
        let (result, failed, error) = if matches!(operation, Binary::Divide | Binary::Remainder) {
            let zero = self.value(format!("icmp eq i{bits} {right}, 0"));
            let zero_error = self.static_error_descriptor(FailureKind::DivisionByZero.message());
            let (failed, error) = if scalar.signed() {
                let overflow = self.signed_division_overflow(left, right, scalar);
                let failed = self.value(format!("or i1 {zero}, {overflow}"));
                let error = self.value(format!(
                    "select i1 {zero}, i128 {zero_error}, i128 {overflow_error}"
                ));
                (failed, error)
            } else {
                (zero, zero_error)
            };
            // The result on the error path is discarded. Keep div/rem defined on both paths.
            let safe_right = self.value(format!("select i1 {failed}, i{bits} 1, i{bits} {right}"));
            let result = self.integer_division(operation, left, &safe_right, scalar);
            (result, failed, error)
        } else {
            let (result, failed) =
                self.integer_arithmetic_with_overflow(operation, left, right, scalar);
            (result, failed, overflow_error)
        };
        let payload = self.widen_cell_data(result, bits);
        self.scalar_result(&failed, &payload, &error)
    }

    fn static_error_descriptor(&mut self, error: &str) -> String {
        let data = self.globals.text(error);
        let pointer = self.value(format!("ptrtoint ptr {data} to i128"));
        self.value(format!(
            "or i128 {pointer}, {}",
            (error.len() as u128) << 64
        ))
    }

    fn scalar_result(&mut self, failed: &str, ok: &str, error: &str) -> String {
        self.globals.scalar_result = true;
        self.globals.cell_arrays = true;
        self.globals.text_storage = true;
        let tag = self.value(format!("zext i1 {failed} to i128"));
        let payload = self.value(format!("select i1 {failed}, i128 {error}, i128 {ok}"));
        let map = self.value(format!(
            "call ptr @__vita_scalar_result(i128 {tag}, i128 {payload}, i1 {failed})"
        ));
        self.wrap_cell(&map)
    }

    fn primitive_format(&mut self, args: &[Expression], values: &[String]) -> String {
        self.use_primitive_runtime();
        self.globals.primitive_quad |= args
            .iter()
            .any(|arg| arg.ty.scalar() == Some(Scalar::Float(128)));
        if args.iter().all(|arg| {
            let scalar = arg.ty.scalar().unwrap();
            scalar == Scalar::Str || scalar.integer() && (scalar.bits() <= 64 || scalar.signed())
        }) {
            return self.primitive_format_typed(args, values);
        }
        let count = args.len();
        let layout = format!("[{count} x [3 x i64]]");
        let parts = self.primitive_slot(layout.clone());
        for (index, (arg, value)) in args.iter().zip(values).enumerate() {
            let mut scalar = arg.ty.scalar().unwrap();
            let mut value = value.clone();
            if scalar.narrow_float() {
                value = self.float_convert(&value, scalar, Scalar::Float(32));
                scalar = Scalar::Float(32);
            }
            let bits = scalar.bits();
            let value = if bits == 128 {
                value.clone()
            } else {
                let extend = if scalar.signed() { "sext" } else { "zext" };
                self.value(format!("{extend} i{bits} {value} to i128"))
            };
            let (low, high) = self.split_primitive(&value);
            let kind = kind(scalar);
            let cell = self.value(format!(
                "getelementptr inbounds {layout}, ptr {parts}, i64 0, i64 {index}"
            ));
            let pair = self.value(format!(
                "insertvalue [3 x i64] zeroinitializer, i64 {low}, 0"
            ));
            let pair = self.value(format!("insertvalue [3 x i64] {pair}, i64 {high}, 1"));
            let data = self.value(format!("insertvalue [3 x i64] {pair}, i64 {kind}, 2"));
            self.line(format!("store [3 x i64] {data}, ptr {cell}, align 8"));
        }
        let address = self.value(format!("ptrtoint ptr {parts} to i64"));
        self.value(format!(
            "call i128 @__vita_rt_primitives_format(i64 {address}, i64 {count})"
        ))
    }

    fn primitive_format_typed(&mut self, args: &[Expression], values: &[String]) -> String {
        enum Part<'a> {
            Text { address: String, length: String },
            Integer(Scalar, &'a str),
        }

        // The decimal renderer writes at most the digits of the largest
        // magnitude plus a sign for signed inputs. With fewer than 2^64 parts
        // of fewer than 2^63 bytes, the sum fits in i128.
        let mut fixed_capacity = 0u128;
        let mut capacity = "0".to_owned();
        let mut parts = Vec::with_capacity(args.len());
        for (arg, value) in args.iter().zip(values) {
            let scalar = arg.ty.scalar().unwrap();
            if scalar != Scalar::Str {
                let magnitude = if scalar.signed() {
                    1u128 << (scalar.bits() - 1)
                } else {
                    u128::MAX >> (128 - scalar.bits())
                };
                fixed_capacity += u128::from(magnitude.ilog10() + 1) + u128::from(scalar.signed());
                parts.push(Part::Integer(scalar, value));
                continue;
            }
            let address = self.value(format!("trunc i128 {value} to i64"));
            let length = if let ExpressionKind::Text(text) = &arg.kind {
                fixed_capacity += text.len() as u128;
                text.len().to_string()
            } else {
                let high = self.value(format!("lshr i128 {value}, 64"));
                let length = self.value(format!("and i128 {high}, {}", i64::MAX));
                capacity = self.value(format!("add i128 {capacity}, {length}"));
                self.value(format!("trunc i128 {length} to i64"))
            };
            parts.push(Part::Text { address, length });
        }
        let capacity = self.value(format!("add i128 {capacity}, {fixed_capacity}"));
        let output = self.value(format!("call i64 @__vita_format_allocate(i128 {capacity})"));
        let mut size = "0".to_owned();
        for part in parts {
            let cursor = self.value(format!("add i64 {output}, {size}"));
            let length = match part {
                Part::Text { address, length } => {
                    self.line(format!(
                        "call void @__vita_raw_primitive_copy_bytes(i64 {cursor}, i64 {address}, i64 {length})"
                    ));
                    length
                }
                Part::Integer(scalar, value) if scalar.bits() == 128 => self.value(format!(
                    "call i64 @__vita_rt_primitives_render_integer(i64 {cursor}, i128 {value})"
                )),
                Part::Integer(scalar, value) => {
                    let signed = scalar.signed();
                    let value = if scalar.bits() == 64 {
                        value.to_owned()
                    } else {
                        let extend = if signed { "sext" } else { "zext" };
                        self.value(format!("{extend} i{} {value} to i64", scalar.bits()))
                    };
                    self.value(format!(
                        "call i64 @__vita_format_integer64(i64 {cursor}, i64 {value}, i1 {signed})"
                    ))
                }
            };
            size = self.value(format!("add i64 {size}, {length}"));
        }
        self.value(format!(
            "call i128 @__vita_raw_text_descriptor(i64 {output}, i64 {size})"
        ))
    }
}
