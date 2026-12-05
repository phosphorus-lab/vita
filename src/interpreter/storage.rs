use super::*;
use crate::ir::StorageOp;
use std::collections::HashMap;

fn identity(value: &Value) -> *const () {
    match value {
        Value::Cell(cell, _) => Rc::as_ptr(cell).cast(),
        Value::CellMap(map, _) => Rc::as_ptr(map).cast(),
        _ => unreachable!("checked storage operation"),
    }
}

pub(super) fn evaluate(op: StorageOp, values: &[Value]) -> Value {
    match op {
        StorageOp::Same => Value::Boolean(identity(&values[0]) == identity(&values[1])),
        StorageOp::Copy => match &values[0] {
            Value::Cell(cell, _) => {
                Value::Cell(Rc::new(RefCell::new(cell.borrow().clone())), false)
            }
            Value::CellMap(map, _) => {
                Value::CellMap(Rc::new(RefCell::new(map.borrow().clone())), false)
            }
            _ => unreachable!("checked storage copy"),
        },
        StorageOp::Clone => deep_copy(&values[0]),
    }
}

fn deep_copy(root: &Value) -> Value {
    let mut copies = HashMap::new();
    let mut pending = Vec::new();
    let result = copy_once(root, &mut copies, &mut pending);
    while let Some((source, dest)) = pending.pop() {
        let storage = match source.borrow().as_ref() {
            CellMapStorage::EmptyArray { inner_lengths } => CellMapStorage::EmptyArray {
                inner_lengths: inner_lengths.clone(),
            },
            CellMapStorage::Entries(entries) => CellMapStorage::Entries(
                entries
                    .iter()
                    .map(|child| copy_once(child, &mut copies, &mut pending))
                    .collect(),
            ),
        };
        *dest.borrow_mut() = Rc::new(storage);
    }
    result
}

fn copy_once(
    value: &Value,
    copies: &mut HashMap<*const (), Value>,
    pending: &mut Vec<(CellMap, CellMap)>,
) -> Value {
    copies
        .entry(identity(value))
        .or_insert_with(|| match value {
            Value::Cell(cell, _) => {
                Value::Cell(Rc::new(RefCell::new(cell.borrow().clone())), false)
            }
            Value::CellMap(source, _) => {
                let dest = cell_map(CellMapStorage::Entries(Vec::new()));
                pending.push((source.clone(), dest.clone()));
                Value::CellMap(dest, false)
            }
            _ => unreachable!("checked storage clone"),
        })
        .clone()
}
