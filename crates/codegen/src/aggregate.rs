//! Native storage plans for records and enum discriminants.
//! The interpreter continues to execute the Checked IR representation.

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

pub(super) fn can_inline_field(scalar: Scalar) -> bool {
    !scalar.managed_bytes() && (scalar.bits() <= 32 || scalar.bits() == 64 && !scalar.floating())
}

/// Only a compiler-generated enum literal can omit its tag cell.
pub(super) fn inline_enum_header(ty: &Type, elements: &[Expression]) -> Option<u64> {
    let Type::CellEnum { variants, .. } = ty else {
        return None;
    };
    let ([tag] | [tag, _]) = elements else {
        return None;
    };
    let ExpressionKind::CellNew(tag) = &tag.kind else {
        return None;
    };
    if tag.ty != Type::Scalar(Scalar::Usize) {
        return None;
    }
    let ExpressionKind::Integer(tag) = tag.kind else {
        return None;
    };
    let tag = u32::try_from(tag).ok()?;
    let (_, payload) = variants.get(tag as usize)?;
    if elements.len() != 1 + usize::from(payload.is_some()) {
        return None;
    }
    Some((1 << 63) | (u64::from(tag) << 2) | elements.len() as u64)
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

/// These initializers contain only fresh unmanaged scalars. They can publish
/// a value in the frame before any program operation can observe a field cell.
pub(super) fn deferred_records(function: &Function, private: &Records) -> Records {
    let mut remaining = FRAME_BUDGET;
    function
        .body
        .statements
        .iter()
        .filter_map(|statement| {
            let vita_core::ir::Statement::Initialize { local, value } = statement else {
                return None;
            };
            let info = &function.locals[*local];
            if info.drop.is_some() || private.contains_key(local) {
                return None;
            }
            let fields = fields(&info.ty)?;
            let payloads = initializer(value)?;
            let bytes = 16 * fields.len() as u32;
            if bytes > remaining
                || payloads.len() != fields.len()
                || !payloads
                    .iter()
                    .zip(&fields)
                    .all(|(value, &scalar)| value.ty == Type::Scalar(scalar))
            {
                return None;
            }
            remaining -= bytes;
            Some((*local, fields))
        })
        .collect()
}

/// A private record literal and the immediately following enum constructor may
/// share an allocation when the constructor performs the record's last use.
pub(super) fn local_enum_payload(value: &Expression, local: usize) -> Option<u64> {
    let value = copy_operand(value);
    let ExpressionKind::CellRecordNew(elements) = &value.kind else {
        return None;
    };
    let [_, payload] = elements.as_slice() else {
        return None;
    };
    let ExpressionKind::ReleaseCells {
        value: payload,
        locals,
    } = &copy_operand(payload).kind
    else {
        return None;
    };
    if locals.as_slice() != [local]
        || !matches!(payload.kind, ExpressionKind::Local(index) if index == local)
    {
        return None;
    }
    inline_enum_header(&value.ty, elements)
}

pub(super) struct EnumPayload<'a> {
    pub(super) local: usize,
    pub(super) literal: &'a Expression,
    pub(super) header: u64,
}

pub(super) fn enum_payload<'a>(
    init: &'a vita_core::ir::Statement,
    variant: &Expression,
) -> Option<EnumPayload<'a>> {
    let vita_core::ir::Statement::Initialize { local, value } = init else {
        return None;
    };
    let literal = record_constructor(value)?;
    let header = local_enum_payload(variant, *local)?;
    Some(EnumPayload {
        local: *local,
        literal,
        header,
    })
}

fn copy_operand(value: &Expression) -> &Expression {
    match &value.kind {
        ExpressionKind::CellAccess {
            cell,
            shared: false,
        } => cell,
        _ => value,
    }
}

pub(super) fn record_constructor(value: &Expression) -> Option<&Expression> {
    let value = copy_operand(value);
    let Type::CellRecord { fields, .. } = &value.ty else {
        return None;
    };
    let ExpressionKind::CellRecordNew(elements) = &value.kind else {
        return None;
    };
    ((1..=32).contains(&elements.len()) && elements.len() == fields.len()).then_some(value)
}

/// A freshly stored compact record that may own one reference to an updated
/// scalar. An enum payload is always at slot 1. The runtime also checks the
/// actual slot and reference count before changing its representation.
pub(super) struct CapturedField {
    pub(super) root: usize,
    pub(super) in_enum: bool,
    pub(super) field: usize,
}

pub(super) fn captured_field(
    preceding: &[vita_core::ir::Statement],
    source: usize,
    scalar: Scalar,
) -> Option<CapturedField> {
    use vita_core::ir::Statement;

    fn binding(statement: &Statement) -> Option<(usize, &Expression)> {
        match statement {
            Statement::Initialize { local, value } | Statement::Assign { local, value } => {
                Some((*local, value))
            }
            _ => None,
        }
    }

    if !can_inline_field(scalar) {
        return None;
    }
    let (last, earlier) = preceding.split_last()?;
    let (root, value) = binding(last)?;
    let (literal, in_enum) = if let Some(record) = record_constructor(value) {
        (record, false)
    } else {
        let value = copy_operand(value);
        let ExpressionKind::CellRecordNew(elements) = &value.kind else {
            return None;
        };
        inline_enum_header(&value.ty, elements)?;
        let [_, payload] = elements.as_slice() else {
            return None;
        };
        let record = if let Some(record) = record_constructor(payload) {
            record
        } else {
            let (record, init) = binding(earlier.last()?)?;
            local_enum_payload(value, record)?;
            record_constructor(init)?
        };
        (record, true)
    };
    let ExpressionKind::CellRecordNew(elements) = &literal.kind else {
        return None;
    };
    let field = elements.iter().position(|element| {
        element.ty == Type::Cell(scalar)
            && matches!(copy_operand(element).kind, ExpressionKind::Local(id) if id == source)
    })?;
    Some(CapturedField {
        root,
        in_enum,
        field,
    })
}

pub(super) fn reusable_records(function: &Function) -> BTreeMap<usize, usize> {
    fn collect(
        function: &Function,
        block: &vita_core::ir::Block,
        records: &mut BTreeMap<usize, usize>,
    ) {
        use vita_core::ir::Statement;
        for statement in &block.statements {
            match statement {
                Statement::Assign { local, value } => {
                    let info = &function.locals[*local];
                    if info.drop.is_none()
                        && let Type::CellRecord { fields, .. } = &info.ty
                        && record_constructor(value).is_some_and(|literal| literal.ty == info.ty)
                    {
                        records.insert(*local, fields.len());
                    }
                }
                Statement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    collect(function, then_block, records);
                    collect(function, else_block, records);
                }
                Statement::Match { arms, .. } => {
                    for arm in arms {
                        collect(function, &arm.body, records);
                    }
                }
                Statement::Block(body)
                | Statement::For { body, .. }
                | Statement::While { body, .. }
                | Statement::Loop { body, .. } => collect(function, body, records),
                _ => {}
            }
        }
    }
    let mut records = BTreeMap::new();
    collect(function, &function.body, &mut records);
    records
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
    fn inline_enum_tag_rejects_an_unknown_variant_and_a_missing_payload() {
        let ty = Type::CellEnum {
            name: "Maybe".into(),
            variants: vec![
                ("Empty".into(), None),
                ("Present".into(), Some(Type::Cell(Scalar::Usize))),
            ],
        };
        let span = Span { line: 1, column: 1 };
        let cell = |number| Expression {
            kind: ExpressionKind::CellNew(Box::new(Expression {
                kind: ExpressionKind::Integer(number),
                ty: Type::Scalar(Scalar::Usize),
                span,
            })),
            ty: Type::Cell(Scalar::Usize),
            span,
        };
        assert_eq!(inline_enum_header(&ty, &[cell(0)]), Some((1 << 63) | 1));
        assert_eq!(
            inline_enum_header(&ty, &[cell(1), cell(99)]),
            Some((1 << 63) | 4 | 2)
        );
        assert_eq!(inline_enum_header(&ty, &[cell(1)]), None);
        assert_eq!(inline_enum_header(&ty, &[cell(2)]), None);
    }

    #[test]
    fn capture_plan_rejects_wrong_sources_types_and_intervening_releases() {
        let scalar = Scalar::Usize;
        let span = Span { line: 1, column: 1 };
        let capture = Statement::Initialize {
            local: 1,
            value: Expression {
                ty: Type::CellRecord {
                    name: "Record".into(),
                    fields: vec![("id".into(), Type::Cell(scalar))],
                },
                kind: ExpressionKind::CellRecordNew(vec![Expression {
                    kind: ExpressionKind::Local(0),
                    ty: Type::Cell(scalar),
                    span,
                }]),
                span,
            },
        };
        let preceding = std::slice::from_ref(&capture);
        let field = captured_field(preceding, 0, scalar).unwrap();
        assert_eq!((field.root, field.field, field.in_enum), (1, 0, false));
        assert!(captured_field(preceding, 2, scalar).is_none());
        assert!(captured_field(preceding, 0, Scalar::Bool).is_none());
        assert!(captured_field(&[capture, Statement::ReleaseCell(1)], 0, scalar).is_none());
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
