use super::*;
use vita_core::ir::TimeOp;

pub(super) fn emit_declarations(output: &mut String, globals: &Globals) {
    if globals.clock_gettime || !globals.count_workers.is_empty() {
        output.push_str("declare i32 @clock_gettime(i32, ptr)\n");
    }
    if globals.clock_nanosleep {
        output.push_str("declare i32 @clock_nanosleep(i32, i32, ptr, ptr)\n");
    }
}

impl Emitter<'_, '_> {
    fn timespec_slot(&mut self) -> String {
        let index = self.primitive_slots.len();
        self.primitive_slots.push("{ i64, i64 }".into());
        format!("%primitive.slot.{index}")
    }

    pub(super) fn time(&mut self, op: TimeOp, args: &[Expression], span: Span) -> Option<String> {
        if matches!(op, TimeOp::RequireReading | TimeOp::RequireRange) {
            let valid = self.expression(&args[0])?;
            let kind = match op {
                TimeOp::RequireReading => FailureKind::ClockRead,
                _ => FailureKind::ClockRange,
            };
            self.guard(&valid, kind, span);
            return Some(String::new());
        }

        assert!(
            !self.globals.freestanding,
            "checked time call requires the hosted ABI"
        );
        let mut args = args
            .iter()
            .map(|arg| self.expression(arg))
            .collect::<Option<Vec<_>>>()?;
        let remaining = self.timespec_slot();
        self.line(format!(
            "store {{ i64, i64 }} zeroinitializer, ptr {remaining}"
        ));
        let status = match op {
            TimeOp::GetTime => {
                self.globals.clock_gettime = true;
                let clock = args.pop().expect("checked clock argument");
                self.value(format!(
                    "call i32 @clock_gettime(i32 {clock}, ptr {remaining})"
                ))
            }
            TimeOp::NanoSleep => {
                self.globals.clock_nanosleep = true;
                let request = self.timespec_slot();
                let seconds = &args[0];
                let nanos = &args[1];
                let timespec = self.value(format!(
                    "insertvalue {{ i64, i64 }} zeroinitializer, i64 {seconds}, 0"
                ));
                let timespec = self.value(format!(
                    "insertvalue {{ i64, i64 }} {timespec}, i64 {nanos}, 1"
                ));
                self.line(format!("store {{ i64, i64 }} {timespec}, ptr {request}"));
                self.value(format!(
                    "call i32 @clock_nanosleep(i32 1, i32 0, ptr {request}, ptr {remaining})"
                ))
            }
            _ => unreachable!("time guards handled above"),
        };
        let timespec = self.value(format!("load {{ i64, i64 }}, ptr {remaining}"));
        let status = self.value(format!("sext i32 {status} to i64"));
        let seconds = self.value(format!("extractvalue {{ i64, i64 }} {timespec}, 0"));
        let nanos = self.value(format!("extractvalue {{ i64, i64 }} {timespec}, 1"));
        Some(self.i64_array([status, seconds, nanos]))
    }
}
