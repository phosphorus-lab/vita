use std::fmt::Write;
use std::sync::OnceLock;
use vita_core::ir::Type;

use super::bootstrap::{WIDE, WORD};

use vita_core::ir::PrimitiveOp;

use super::{Emitter, Expression, FailureKind, Scalar, Span, scalars};

pub(super) fn emit_sqrt_declarations(output: &mut String, used: [bool; 3]) {
    for (enabled, bits) in used.into_iter().zip([32, 64, 128]) {
        if enabled {
            let (name, format) = sqrt_declaration(bits);
            writeln!(output, "declare {format} @{name}({format})").unwrap();
        }
    }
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
        Scalar::Float(32) => 2,
        Scalar::Float(64) => 3,
        Scalar::Float(128) => 4,
        Scalar::Bool => 5,
        Scalar::Char => 6,
        Scalar::Str => 7,
        Scalar::Float(_) => unreachable!("checked float width"),
    }
}

pub(super) fn emit_runtime(output: &mut String) {
    static IR: OnceLock<String> = OnceLock::new();
    output.push_str(include_str!("primitive_abi.ll"));
    output.push_str(super::host_services::hex_kernel());
    output.push_str(include_str!("hex_native.ll"));
    output.push_str(IR.get_or_init(|| {
        super::bootstrap::lower(
            include_str!("../../../runtime/bootstrap/primitives.vita"),
            "primitives",
            &[
                ("allocate", &[WORD], Type::Scalar(WORD)),
                ("deallocate", &[WORD], Type::Unit),
                ("load_word", &[WORD], Type::Scalar(WORD)),
                ("store_word", &[WORD, WORD], Type::Unit),
                ("load_wide", &[WORD], Type::Scalar(WIDE)),
                ("store_wide", &[WORD, WIDE], Type::Unit),
                ("load_byte", &[WORD], Type::Scalar(WORD)),
                ("store_byte", &[WORD, WORD], Type::Unit),
                ("narrow_word", &[WIDE], Type::Scalar(WORD)),
                ("widen_word", &[WORD], Type::Scalar(WIDE)),
                ("text_descriptor", &[WORD, WORD], Type::Scalar(WIDE)),
                ("primitive_copy_bytes", &[WORD, WORD, WORD], Type::Unit),
                ("primitive_allocation_failure", &[], Type::Unit),
                ("parse_float", &[WORD, WORD, WORD], Type::Scalar(WORD)),
                ("format_float", &[WORD, WIDE, WORD], Type::Scalar(WORD)),
            ],
        )
    }));
}

impl Emitter<'_, '_> {
    pub(super) fn primitive(
        &mut self,
        op: PrimitiveOp,
        args: &[Expression],
        expression: &Expression,
    ) -> Option<String> {
        let depth = self.temporaries.len();
        let mut values = Vec::with_capacity(args.len());
        for arg in args {
            let value = self.expression(arg)?;
            self.track_value(&value, &arg.ty);
            values.push(value);
        }
        let result = match op {
            PrimitiveOp::Format => self.primitive_format(args, &values),
            PrimitiveOp::Parse(scalar) => self.primitive_parse(&values[0], scalar),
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
                let bits = args[0].ty.scalar().unwrap().bits();
                self.globals.primitive_sqrt[(bits.ilog2() - 5) as usize] = true;
                let (name, format) = sqrt_declaration(bits);
                let value = self.value(format!("bitcast i{bits} {} to {format}", values[0]));
                let root = self.value(format!("call {format} @{name}({format} {value})"));
                self.value(format!("bitcast {format} {root} to i{bits}"))
            }
            PrimitiveOp::IsNan | PrimitiveOp::IsFinite => {
                let bits = args[0].ty.scalar().unwrap().bits();
                let magnitude = (1u128 << (bits - 1)) - 1;
                let mantissa = match bits {
                    32 => 23,
                    64 => 52,
                    128 => 112,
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
            PrimitiveOp::TextSlice => {
                self.globals.text_storage = true;
                let (low, high) = self.split_primitive(&values[0]);
                let length = self.value(format!("and i64 {high}, {}", i64::MAX));
                let (from, to) = (&values[1], &values[2]);
                let ordered = self.value(format!("icmp ule i64 {from}, {to}"));
                let bounded = self.value(format!("icmp ule i64 {to}, {length}"));
                let valid = self.value(format!("and i1 {ordered}, {bounded}"));
                self.guard(&valid, FailureKind::InvalidUtf8Slice, expression.span);
                let base = self.value(format!("inttoptr i64 {low} to ptr"));
                let start = self.value(format!(
                    "call i1 @__vita_text_boundary(ptr {base}, i64 {length}, i64 {from})"
                ));
                let end = self.value(format!(
                    "call i1 @__vita_text_boundary(ptr {base}, i64 {length}, i64 {to})"
                ));
                let valid = self.value(format!("and i1 {start}, {end}"));
                self.guard(&valid, FailureKind::InvalidUtf8Slice, expression.span);
                let data = self.value(format!("getelementptr i8, ptr {base}, i64 {from}"));
                let bytes = self.value(format!("sub i64 {to}, {from}"));
                self.value(format!(
                    "call i128 @__vita_text_copy(ptr {data}, i64 {bytes})"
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
                let (address, high) = self.split_primitive(&values[0]);
                let size = self.value(format!("and i64 {high}, {}", i64::MAX));
                let index = &values[1];
                let valid = self.value(format!("icmp ult i64 {index}, {size}"));
                self.guard(&valid, FailureKind::Bounds, expression.span);
                let base = self.value(format!("inttoptr i64 {address} to ptr"));
                let ptr = self.value(format!("getelementptr i8, ptr {base}, i64 {index}"));
                let byte = self.value(format!("load i8, ptr {ptr}"));
                self.value(format!("zext i8 {byte} to i64"))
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
        self.globals.primitive_parse = true;
        self.globals.cell_arrays = true;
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
        let tag = self.value(format!("zext i1 {failed} to i128"));
        let error = "invalid input";
        let error_data = self.globals.text(error);
        let error_ptr = self.value(format!("ptrtoint ptr {error_data} to i128"));
        let error_desc = self.value(format!(
            "or i128 {error_ptr}, {}",
            (error.len() as u128) << 64
        ));
        let payload = self.value(format!(
            "select i1 {failed}, i128 {error_desc}, i128 {parsed}"
        ));
        let map = self.value(format!(
            "call ptr @__vita_scalar_result(i128 {tag}, i128 {payload}, i1 {failed})"
        ));
        self.wrap_cell(&map)
    }

    fn primitive_format(&mut self, args: &[Expression], values: &[String]) -> String {
        self.use_primitive_runtime();
        let count = args.len();
        let layout = format!("[{count} x [3 x i64]]");
        let parts = self.primitive_slot(layout.clone());
        for (index, (arg, value)) in args.iter().zip(values).enumerate() {
            let scalar = arg.ty.scalar().unwrap();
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
}
