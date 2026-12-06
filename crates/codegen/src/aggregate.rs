//! Scalar storage for private records. Checked IR remains the interpreter's
//! execution model. The native emitter consumes only replayed storage plans.

use std::collections::{BTreeMap, BTreeSet};
use vita_core::ir::{Expression, ExpressionKind, Function, Program, Scalar, Type};

use super::{dense_array, is_managed_bytes, ty};

const MAX_FIELDS: usize = 8;
const FRAME_BUDGET: u32 = 1024;

/// At most one scalarized parameter per function limits code duplication.
/// Every edge in the verified summary stays within the read-only set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Borrow {
    pub(super) ordinal: usize,
    pub(super) local: usize,
}

#[derive(Default)]
pub(super) struct Borrows(BTreeMap<usize, Borrow>);

impl Borrows {
    pub(super) fn get(&self, index: &usize) -> Option<&Borrow> {
        self.0.get(index)
    }
}
pub(super) type Records = BTreeMap<usize, Vec<Scalar>>;

fn fields(ty: &Type) -> Option<Vec<Scalar>> {
    let Type::CellRecord { fields, .. } = ty else {
        return None;
    };
    if !(1..=MAX_FIELDS).contains(&fields.len()) {
        return None;
    }
    fields
        .iter()
        .map(|(_, ty)| {
            let Type::Cell(scalar) = ty else { return None };
            (!is_managed_bytes(&Type::Scalar(*scalar))).then_some(*scalar)
        })
        .collect()
}

pub(super) fn initializer(value: &Expression) -> Option<Vec<&Expression>> {
    let value = match &value.kind {
        ExpressionKind::CellAccess {
            cell,
            shared: false,
        } => cell,
        _ => value,
    };
    let ExpressionKind::CellRecordNew(elements) = &value.kind else {
        return None;
    };
    elements
        .iter()
        .map(|element| match &element.kind {
            ExpressionKind::CellNew(value) => Some(value.as_ref()),
            _ => None,
        })
        .collect()
}

// A copy-mode wrapper does not expose a shared write grant. Cleanup wrappers
// still execute at the original evaluation point in the emitter.
pub(super) fn local(value: &Expression) -> Option<usize> {
    match &value.kind {
        ExpressionKind::Local(local) => Some(*local),
        ExpressionKind::ReleaseCells { value, .. }
        | ExpressionKind::CellAccess {
            cell: value,
            shared: false,
        } => local(value),
        _ => None,
    }
}

pub(super) fn field_read(value: &Expression) -> Option<(usize, &Expression, usize)> {
    let ExpressionKind::CellRecordField { receiver, field } = &value.kind else {
        return None;
    };
    Some((local(receiver)?, receiver, *field))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Certificate {
    pub(super) local: usize,
    pub(super) fields: Vec<Scalar>,
}

pub(super) fn infer_borrows(program: &Program, included: &BTreeSet<usize>) -> Borrows {
    // Assume each proposed parameter is private initially. Re-audit callers
    // whenever a callee fails. A surviving recursive edge only forwards a
    // value to another use in the same closed set, so no execution can reach
    // an identity-observing or mutating use through that edge.
    let mut borrows = Borrows(
        included
            .iter()
            .filter_map(|&index| {
                let function = &program.functions[index];
                if function.receiver {
                    return None;
                }
                function
                    .parameters
                    .iter()
                    .enumerate()
                    .find_map(|(ordinal, &local)| {
                        fields(&function.locals[local].ty)?;
                        Some((index, Borrow { ordinal, local }))
                    })
            })
            .collect(),
    );
    loop {
        let rejected: Vec<_> = borrows
            .0
            .iter()
            .filter_map(|(&index, &borrow)| {
                let function = &program.functions[index];
                let proof = Certificate {
                    local: borrow.local,
                    fields: fields(&function.locals[borrow.local].ty).unwrap(),
                };
                (!verify(function, &borrows, Some(borrow.local), &proof)).then_some(index)
            })
            .collect();
        if rejected.is_empty() {
            return borrows;
        }
        for index in rejected {
            borrows.0.remove(&index);
        }
    }
}

fn verify(
    function: &Function,
    borrows: &Borrows,
    parameter: Option<usize>,
    proof: &Certificate,
) -> bool {
    let Some(info) = function.locals.get(proof.local) else {
        return false;
    };
    if info.drop.is_some() || fields(&info.ty).as_ref() != Some(&proof.fields) {
        return false;
    }
    let initializer = if parameter == Some(proof.local) {
        if !function.parameters.contains(&proof.local) {
            return false;
        }
        None
    } else {
        if function.parameters.contains(&proof.local) {
            return false;
        }
        let Some((ordinal, _)) =
            function
                .body
                .statements
                .iter()
                .enumerate()
                .find(|(_, statement)| {
                    matches!(statement, vita_core::ir::Statement::Initialize { local, value }
                    if *local == proof.local && initializer(value).is_some_and(|payloads| {
                        payloads.len() == proof.fields.len()
                            && payloads.iter().zip(&proof.fields).all(|(value, &scalar)| {
                                value.ty == Type::Scalar(scalar)
                            })
                    }))
                })
        else {
            return false;
        };
        Some(ordinal)
    };
    dense_array::audit_record(
        function,
        proof.local,
        initializer,
        parameter.is_some_and(|p| p == proof.local),
        borrows,
    )
}

pub(super) fn frame_records(
    function: &Function,
    borrows: &Borrows,
    parameter: Option<usize>,
) -> Records {
    let mut remaining = FRAME_BUDGET;
    function
        .locals
        .iter()
        .enumerate()
        .filter_map(|(local, info)| {
            let proof = Certificate {
                local,
                fields: fields(&info.ty)?,
            };
            let parameter = parameter == Some(local);
            // Target layout rounds each scalar field to no more than 16 bytes,
            // including alignment. Charge conservatively across the frame.
            let bytes = 16 * proof.fields.len() as u32;
            if (!parameter && bytes > remaining)
                || !verify(function, borrows, parameter.then_some(local), &proof)
            {
                return None;
            }
            if !parameter {
                remaining -= bytes;
            }
            Some((local, proof.fields))
        })
        .collect()
}

pub(super) fn layout(fields: &[Scalar]) -> String {
    let fields = fields
        .iter()
        .map(|&scalar| ty(&Type::Scalar(scalar)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{{ {fields} }}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use vita_core::{
        diagnostic::Span,
        ir::{Block, Local, Statement},
    };

    fn sample() -> (Function, Certificate) {
        let scalar = Scalar::Usize;
        let layout = Type::CellRecord {
            name: "Sample".into(),
            fields: vec![("field".into(), Type::Cell(scalar))],
        };
        let span = Span { line: 1, column: 1 };
        let local = Expression {
            kind: ExpressionKind::Local(0),
            ty: layout.clone(),
            span,
        };
        let field = Expression {
            kind: ExpressionKind::CellRecordField {
                receiver: Box::new(local),
                field: 0,
            },
            ty: Type::Cell(scalar),
            span,
        };
        (
            Function {
                name: "read".into(),
                parameters: vec![0],
                result: Type::Scalar(scalar),
                receiver: false,
                locals: vec![Local {
                    name: "sample".into(),
                    ty: layout,
                    mutable: false,
                    drop: None,
                }],
                body: Block {
                    statements: vec![Statement::Return(Expression {
                        kind: ExpressionKind::CellRead(Box::new(field)),
                        ty: Type::Scalar(scalar),
                        span,
                    })],
                    locals: vec![0],
                    returns: true,
                },
            },
            Certificate {
                local: 0,
                fields: vec![scalar],
            },
        )
    }

    #[test]
    fn aggregate_storage_certificate_replays_against_checked_ir() {
        let (function, certificate) = sample();
        assert!(verify(
            &function,
            &Borrows::default(),
            Some(0),
            &certificate
        ));
        assert!(!verify(&function, &Borrows::default(), None, &certificate));
        let forged = Certificate {
            local: 0,
            fields: vec![Scalar::Bool],
        };
        assert!(!verify(&function, &Borrows::default(), Some(0), &forged));
    }

    #[test]
    fn replay_rejects_a_certificate_after_a_field_reference_escapes() {
        let (mut function, certificate) = sample();
        let Statement::Return(value) = &mut function.body.statements[0] else {
            unreachable!()
        };
        let ExpressionKind::CellRead(cell) = &value.kind else {
            unreachable!()
        };
        *value = cell.as_ref().clone();
        function.result = value.ty.clone();
        assert!(!verify(
            &function,
            &Borrows::default(),
            Some(0),
            &certificate
        ));
    }
}
