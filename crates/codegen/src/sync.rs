use super::*;

impl Emitter<'_, '_> {
    pub(super) fn sync(&mut self, args: &[Expression]) -> Option<String> {
        assert!(!self.globals.freestanding, "sync requires the hosted ABI");
        let mut arguments = Vec::with_capacity(9);
        for argument in args {
            arguments.push(format!("i64 {}", self.expression(argument)?));
        }

        let index = self.primitive_slots.len();
        self.primitive_slots.push("[4 x i64]".into());
        let out = format!("%primitive.slot.{index}");
        let address = self.value(format!("ptrtoint ptr {out} to i64"));
        arguments.push(format!("i64 {address}"));
        self.globals.sync = true;
        self.line(format!(
            "call void @__vita_rt_sync_sync_dispatch({})",
            arguments.join(", ")
        ));

        let fields = self.value(format!("load [4 x i64], ptr {out}"));
        let values = std::array::from_fn::<_, 4, _>(|index| {
            self.value(format!("extractvalue [4 x i64] {fields}, {index}"))
        });
        Some(self.i64_array(values))
    }
}
