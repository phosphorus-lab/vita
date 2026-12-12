use std::sync::OnceLock;

use vita_core::ir::OctetOp;

use super::{Emitter, FailureKind, Span};

pub(super) fn emit_runtime(output: &mut String) {
    static IR: OnceLock<String> = OnceLock::new();
    output.push_str(include_str!("octets_abi.ll"));
    output.push_str(IR.get_or_init(|| crate::bootstrap::modules::OCTETS.lower()));
}

impl Emitter<'_, '_> {
    pub(super) fn octet_operation(&mut self, op: OctetOp, values: &[String], span: Span) -> String {
        let value = &values[0];
        // The scalar ABI already represents floats as their integer bit patterns.
        match op {
            OctetOp::I8ToBits => return self.value(format!("and i64 {value}, 255")),
            OctetOp::I8FromBits => {
                let byte = self.value(format!("trunc i64 {value} to i8"));
                return self.value(format!("sext i8 {byte} to i64"));
            }
            OctetOp::F32ToBits => return self.value(format!("zext i32 {value} to i64")),
            OctetOp::F32FromBits => return self.value(format!("trunc i64 {value} to i32")),
            OctetOp::F64ToBits | OctetOp::F64FromBits => return value.clone(),
            _ => {}
        }

        self.globals.text_storage = true;
        self.globals.octet_runtime = true;

        if op == OctetOp::Zero {
            let fits = self.value(format!("icmp ule i64 {}, {}", values[0], i64::MAX - 8));
            self.guard(&fits, FailureKind::Overflow, span);
            return self.value(format!(
                "call i128 @__vita_rt_octets_zero(i64 {})",
                values[0]
            ));
        }
        let (address, length) = self.octet_address_and_length(&values[0]);
        let call = match op {
            OctetOp::Zero
            | OctetOp::I8ToBits
            | OctetOp::I8FromBits
            | OctetOp::F32ToBits
            | OctetOp::F32FromBits
            | OctetOp::F64ToBits
            | OctetOp::F64FromBits => unreachable!(),
            OctetOp::FromText => {
                format!("i128 @__vita_rt_octets_copy(i64 {address}, i64 {length})")
            }
            OctetOp::FromHex => {
                format!("i128 @__vita_rt_octets_from_hex(i64 {address}, i64 {length})")
            }
            OctetOp::ToHex => format!("i128 @__vita_octets_to_hex(i64 {address}, i64 {length})"),
            OctetOp::Len => return length,
            OctetOp::Read => format!(
                "i64 @__vita_rt_octets_read(i64 {address}, i64 {length}, i64 {}, i64 {}, i1 {})",
                values[1], values[2], values[3]
            ),
            OctetOp::Write => format!(
                "i128 @__vita_rt_octets_write(i128 {}, i64 {address}, i64 {length}, i64 {}, i64 {}, i64 {}, i1 {})",
                values[0], values[1], values[2], values[3], values[4]
            ),
            OctetOp::Find => {
                let (needle, needle_len) = self.octet_address_and_length(&values[3]);
                format!(
                    "i64 @__vita_rt_text_find_octets(i64 {address}, i64 {length}, i64 {}, i64 {}, i64 {needle}, i64 {needle_len}, i64 {}, i64 {})",
                    values[1], values[2], values[4], values[5]
                )
            }
            OctetOp::Slice => format!(
                "i128 @__vita_rt_octets_slice(i64 {address}, i64 {length}, i64 {}, i64 {})",
                values[1], values[2]
            ),
            OctetOp::Concat => {
                let (right, right_len) = self.octet_address_and_length(&values[1]);
                format!(
                    "i128 @__vita_rt_octets_concat(i64 {address}, i64 {length}, i64 {right}, i64 {right_len})"
                )
            }
            OctetOp::ToText => format!(
                "i128 @__vita_octets_to_text(i128 {}, i64 {address}, i64 {length})",
                values[0]
            ),
        };
        self.value(format!("call {call}"))
    }

    fn octet_address_and_length(&mut self, value: &str) -> (String, String) {
        let (address, descriptor) = self.split_primitive(value);
        let length = self.value(format!("and i64 {descriptor}, {}", i64::MAX));
        (address, length)
    }
}
