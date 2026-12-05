//! Stage ordinary writes to a managed i32 array. Its CoW binding detaches
//! on the caller after join. Dirty bits preserve the identities of untouched
//! elements, including elements with the same numerical value as a write.
use super::{Binary, Emitter, Expression, PACKED_I32, Span};

pub(super) struct Journal {
    pub slot: usize,
    pub rows: String,
    len: String,
}

impl Journal {
    /// calloc checks the product; allocation failure takes the serial path.
    /// Each eight-byte row holds i32 data, dirty and owner bytes, and padding.
    pub fn allocate(ir: &mut Emitter<'_, '_>, slot: usize, len: String) -> Self {
        let rows = ir.value(format!("call ptr @calloc(i64 {len}, i64 8)"));
        Self { slot, rows, len }
    }

    pub fn commit(&self, ir: &mut Emitter<'_, '_>) {
        let head = ir.fresh_label();
        let check = ir.fresh_label();
        let apply = ir.fresh_label();
        let next = ir.fresh_label();
        let done = ir.fresh_label();
        let pred = ir.current_label.clone();
        ir.branch(&head);
        ir.label(&head);
        let index = ir.value(format!("phi i64 [0, %{pred}], [%next.{next}, %{next}]"));
        let more = ir.value(format!("icmp ult i64 {index}, {}", self.len));
        ir.conditional(&more, &check, &done);
        ir.label(&check);
        let row = ir.value(format!("getelementptr i64, ptr {}, i64 {index}", self.rows));
        let dirty = ir.value(format!("getelementptr i8, ptr {row}, i64 4"));
        let written = ir.value(format!("load i1, ptr {dirty}"));
        ir.conditional(&written, &apply, &next);
        ir.label(&apply);
        let data = ir.value(format!("load i32, ptr {row}"));
        let data = ir.widen_cell_data(data, 32);
        let new_cell = ir.value(format!("call ptr @__vita_cell_new(i128 {data}, i1 false)"));
        // Transfer the binding's existing owned map into the usual CoW path.
        let handle = ir.value(format!("load {{ptr,i1}}, ptr %slot.{}", self.slot));
        let map = ir.cell_pointer(&handle);
        let new_map = ir.detach_path(&map, std::slice::from_ref(&index), &mut |ir, old| {
            ir.line(format!("call void @__vita_cell_release(ptr {old})"));
            new_cell.clone()
        });
        ir.store_cell(self.slot, &new_map);
        ir.branch(&next);
        ir.label(&next);
        ir.line(format!("%next.{next} = add nuw i64 {index}, 1"));
        ir.branch(&head);
        ir.label(&done);
    }
}

fn row(
    ir: &mut Emitter<'_, '_>,
    slot: usize,
    index: &Expression,
) -> Option<(String, String, String)> {
    let at = ir.expression(index)?;
    let handle = ir.value(format!("load {{ptr,i1}}, ptr %slot.{slot}"));
    let map = ir.cell_pointer(&handle);
    ir.check_array_index(&map, &at, index.span);
    let row = ir.value(format!("getelementptr i64, ptr %rows.{slot}, i64 {at}"));
    if ir.worker.as_ref()?.claims(slot) {
        let owner = ir.value(format!("getelementptr i8, ptr {row}, i64 5"));
        super::parallel_region::claim_byte(ir, &owner);
    }
    Some((row, map, at))
}

fn load(ir: &mut Emitter<'_, '_>, row: &str, map: &str, at: &str) -> String {
    let staged = ir.fresh_label();
    let original = ir.fresh_label();
    let joined = ir.fresh_label();
    let dirty = ir.value(format!("getelementptr i8, ptr {row}, i64 4"));
    let written = ir.value(format!("load i1, ptr {dirty}"));
    ir.conditional(&written, &staged, &original);
    ir.label(&staged);
    let changed = ir.value(format!("load i32, ptr {row}"));
    ir.branch(&joined);
    ir.label(&original);
    let old = ir.value(format!(
        "call i32 @__vita_array_read_i32(ptr {map}, i64 {at})"
    ));
    ir.branch(&joined);
    ir.label(&joined);
    ir.value(format!(
        "phi i32 [{changed}, %{staged}], [{old}, %{original}]"
    ))
}

pub fn read(ir: &mut Emitter<'_, '_>, slot: usize, index: &Expression) -> Option<String> {
    let (row, map, at) = row(ir, slot, index)?;
    Some(load(ir, &row, &map, &at))
}

pub fn store(
    ir: &mut Emitter<'_, '_>,
    slot: usize,
    index: &Expression,
    value: &Expression,
    compound: Option<Binary>,
    span: Span,
) -> Option<()> {
    let (row, map, at) = row(ir, slot, index)?;
    let left = compound.map(|op| (op, load(ir, &row, &map, &at)));
    let right = ir.expression(value)?;
    let result = match left {
        Some((op, left)) => ir.arithmetic(op, &left, &right, PACKED_I32, span),
        None => right,
    };
    ir.line(format!("store i32 {result}, ptr {row}"));
    let dirty = ir.value(format!("getelementptr i8, ptr {row}, i64 4"));
    ir.line(format!("store i1 true, ptr {dirty}"));
    Some(())
}
