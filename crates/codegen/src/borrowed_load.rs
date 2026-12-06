//! A scalar can be loaded through an owning local without taking another
//! reference. Validate every projection before emitting anything. In
//! particular, an index that could rebind its base requires an owned snapshot.
use super::{Emitter, Expression, ExpressionKind as Expr, Type, is_managed_bytes};
use vita_core::ir::Scalar;

enum Location<'a> {
    Local(usize),
    Field(Box<Self>, usize),
    Index(Box<Self>, &'a Expression),
}

fn pure_index(expr: &Expression) -> bool {
    if expr.ty != Type::Scalar(Scalar::Usize) {
        return false;
    }
    match &expr.kind {
        Expr::Integer(_) | Expr::Local(_) => true,
        Expr::CellRead(value) => matches!(value.kind, Expr::Local(_)),
        Expr::CheckedBinary { left, right, .. } | Expr::BinaryProven { left, right, .. } => {
            pure_index(left) && pure_index(right)
        }
        _ => false,
    }
}

/// These operations cannot run user code, release a slot, or rebind the
/// destination during a shared write. Arithmetic and bounds checks still
/// execute in source order.
pub(super) fn stable_operand(expr: &Expression) -> bool {
    match &expr.kind {
        Expr::Integer(_) | Expr::Boolean(_) | Expr::Local(_) => true,
        Expr::CellRead(child)
        | Expr::CellRecordField {
            receiver: child, ..
        } => stable_operand(child),
        Expr::CellArrayIndex { array, index } => stable_operand(array) && pure_index(index),
        Expr::CheckedBinary { left, right, .. } | Expr::BinaryProven { left, right, .. } => {
            stable_operand(left) && stable_operand(right)
        }
        _ => false,
    }
}

impl<'a> Location<'a> {
    fn verify(cell: &'a Expression, emitter: &Emitter<'_, '_>) -> Option<Self> {
        match &cell.kind {
            Expr::Local(slot)
                if !emitter.dense_arrays.contains_key(slot)
                    && !emitter.records.contains_key(slot) =>
            {
                Some(Self::Local(*slot))
            }
            Expr::CellRecordField { receiver, field } => Some(Self::Field(
                Box::new(Self::verify(receiver, emitter)?),
                *field,
            )),
            Expr::CellArrayIndex { array, index } if pure_index(index) => {
                Some(Self::Index(Box::new(Self::verify(array, emitter)?), index))
            }
            _ => None,
        }
    }

    fn pointer(&self, emitter: &mut Emitter<'_, '_>) -> String {
        match self {
            Self::Local(slot) => {
                let handle = emitter.load_cell_handle(*slot);
                emitter.cell_pointer(&handle)
            }
            Self::Field(base, field) => {
                let owner = base.pointer(emitter);
                emitter.map_field_cell(&owner, *field)
            }
            Self::Index(base, index) => {
                let (owner, at) = Self::index(emitter, base, index);
                emitter.indexed_cell(&owner, &at)
            }
        }
    }

    fn index(emitter: &mut Emitter<'_, '_>, base: &Self, index: &Expression) -> (String, String) {
        let owner = base.pointer(emitter);
        let at = emitter
            .expression(index)
            .expect("verified index cannot return");
        if !matches!(base, Self::Local(slot) if emitter.index_is_guarded(*slot, index)) {
            emitter.check_array_index(&owner, &at, index.span);
        }
        (owner, at)
    }
}

impl Emitter<'_, '_> {
    /// Last-use cleanup hands its existing ownership to the consumer. Other
    /// slots are released in their original order, including aliases.
    pub(super) fn take_last_local(
        &mut self,
        value: &Expression,
        dying: impl FnOnce(usize) -> bool,
    ) -> Option<(usize, String)> {
        let (slot, grant) = match &value.kind {
            Expr::Local(slot) => (*slot, None),
            Expr::CellAccess { cell, shared } => {
                let Expr::Local(slot) = cell.kind else {
                    return None;
                };
                (slot, Some(shared))
            }
            _ => return None,
        };
        let info = &self.function.locals[slot];
        if !dying(slot)
            || !super::owns_local(&info.ty)
            || info.drop.is_some()
            || self.records.contains_key(&slot)
            || self.dense_arrays.contains_key(&slot)
        {
            return None;
        }
        let layout = super::ty(&info.ty);
        let owned = if super::is_owned_cell(&info.ty) {
            self.load_cell_handle(slot)
        } else {
            self.value(format!("load {layout}, ptr %slot.{slot}"))
        };
        self.line(format!("store {layout} zeroinitializer, ptr %slot.{slot}"));
        let result = match grant {
            Some(shared) => self.value(format!("insertvalue {layout} {owned}, i1 {shared}, 1")),
            None => owned,
        };
        Some((slot, result))
    }

    pub(super) fn borrowed_load(&mut self, cell: &Expression, ty: &Type) -> Option<String> {
        let scalar = ty.scalar()?;
        let location = Location::verify(cell, self)?;
        if let Some(width) = self.packed_read_width(scalar)
            && let Location::Index(base, index) = &location
        {
            let (owner, at) = Location::index(self, base, index);
            return Some(self.value(format!(
                "call i{width} @__vita_array_read_i{width}(ptr {owner}, i64 {at})"
            )));
        }
        let address = location.pointer(self);
        let result = self.read_cell_data(&address, scalar.bits());
        if is_managed_bytes(ty) {
            self.retain_text(&result);
        }
        Some(result)
    }
}
