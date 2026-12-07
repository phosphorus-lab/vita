//! Prove that a same-module managed argument needs only its transferred owner.
//! The caller still acquires and tracks that owner before evaluating later
//! arguments. The callee receives and releases it through the ordinary ABI.

use std::collections::{BTreeMap, BTreeSet};
use vita_core::ir::{Expression, ExpressionKind, Function, Program, Type};

use super::{dense_array, is_cell_map};

type Ordinals = BTreeSet<usize>;

#[derive(Default)]
pub(super) struct Summaries(BTreeMap<usize, Ordinals>);

impl Summaries {
    pub(super) fn published(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.0.iter().flat_map(|(&function, ordinals)| {
            ordinals.iter().map(move |&ordinal| (function, ordinal))
        })
    }

    pub(super) fn transfers(&self, function: usize, ordinal: usize) -> bool {
        self.0
            .get(&function)
            .is_some_and(|ordinals| ordinals.contains(&ordinal))
    }
}

#[derive(Clone, Copy, Debug)]
struct Certificate {
    function: usize,
    ordinal: usize,
}

pub(super) fn infer(program: &Program, included: &BTreeSet<usize>) -> Summaries {
    let mut summaries = Summaries::default();
    for &index in included {
        let function = &program.functions[index];
        let ordinals: Ordinals = (0..function.parameters.len())
            .filter(|&ordinal| candidate(function, ordinal).is_some())
            .collect();
        if !ordinals.is_empty() {
            summaries.0.insert(index, ordinals);
        }
    }
    loop {
        let rejected: Vec<_> = summaries
            .0
            .iter()
            .flat_map(|(&function, ordinals)| {
                ordinals
                    .iter()
                    .map(move |&ordinal| Certificate { function, ordinal })
            })
            .filter(|&proof| !verify(program, included, &summaries, proof))
            .collect();
        if rejected.is_empty() {
            return summaries;
        }
        for proof in rejected {
            summaries
                .0
                .get_mut(&proof.function)
                .unwrap()
                .remove(&proof.ordinal);
        }
        summaries.0.retain(|_, ordinals| !ordinals.is_empty());
    }
}

fn verify(
    program: &Program,
    included: &BTreeSet<usize>,
    summaries: &Summaries,
    proof: Certificate,
) -> bool {
    let Some(function) = program.functions.get(proof.function) else {
        return false;
    };
    let Some(local) = candidate(function, proof.ordinal) else {
        return false;
    };
    included.contains(&proof.function) && dense_array::audit_managed(function, local, summaries)
}

// Predict only self-contained proofs at an object boundary. The linked object's
// versioned symbol, not this prediction, authorizes dropping the extra lease.
pub(super) fn predicts_read_only(function: &Function, ordinal: usize) -> bool {
    candidate(function, ordinal)
        .is_some_and(|local| dense_array::audit_managed(function, local, &Summaries::default()))
}

fn candidate(function: &Function, ordinal: usize) -> Option<usize> {
    let &local = function.parameters.get(ordinal)?;
    let info = function.locals.get(local)?;
    (!function.receiver && info.drop.is_none() && is_cell_map(&info.ty)).then_some(local)
}

pub(super) struct Audit<'a> {
    aliases: BTreeSet<usize>,
    summaries: &'a Summaries,
}

impl<'a> Audit<'a> {
    pub(super) fn new(local: usize, summaries: &'a Summaries) -> Self {
        Self {
            aliases: BTreeSet::from([local]),
            summaries,
        }
    }

    pub(super) fn aliases(&self, local: usize) -> bool {
        self.aliases.contains(&local)
    }

    pub(super) fn add(&mut self, local: usize) -> bool {
        self.aliases.insert(local)
    }

    pub(super) fn remove(&mut self, local: usize) {
        self.aliases.remove(&local);
    }

    pub(super) fn forwarded<'e>(
        &self,
        function: usize,
        ordinal: usize,
        argument: &'e Expression,
    ) -> Option<Vec<&'e Expression>> {
        self.summaries
            .transfers(function, ordinal)
            .then(|| self.projection(argument))?
    }

    // Walk only checked, permission-preserving projections. Their index and
    // length operands can execute arbitrary code and must be audited as normal.
    pub(super) fn projection<'e>(&self, value: &'e Expression) -> Option<Vec<&'e Expression>> {
        let mut operands = Vec::new();
        self.project(value, &mut operands).then_some(operands)
    }

    fn project<'e>(&self, value: &'e Expression, operands: &mut Vec<&'e Expression>) -> bool {
        match &value.kind {
            ExpressionKind::Local(local) => self.aliases(*local),
            ExpressionKind::CellAccess {
                cell,
                shared: false,
            }
            | ExpressionKind::ReleaseCells { value: cell, .. }
            | ExpressionKind::UnwrapResult(cell)
            | ExpressionKind::CellRecordField { receiver: cell, .. } => {
                self.project(cell, operands)
            }
            ExpressionKind::CellArrayIndex { array, index } => {
                let found = self.project(array, operands);
                operands.push(index);
                found
            }
            ExpressionKind::CheckArrayLength { array, length, .. } => {
                let found = self.project(array, operands);
                operands.push(length);
                found
            }
            _ => false,
        }
    }
}

pub(super) fn managed_match(value: &Expression) -> bool {
    matches!(value.ty, Type::CellEnum { .. } | Type::CellNominal(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use vita_core::{
        diagnostic::Span,
        ir::{Block, Local, Scalar, Statement},
    };

    #[test]
    fn replay_rejects_forged_ordinal_external_target_and_escaping_result() {
        let span = Span::new(1, 1);
        let layout = Type::CellArray(Box::new(Type::Cell(Scalar::Bool)), None);
        let array = Expression {
            kind: ExpressionKind::Local(0),
            ty: layout.clone(),
            span,
        };
        let mut program = Program {
            source_files: Vec::new(),
            structs: vec![],
            entry: 0,
            functions: vec![Function {
                name: "measure".into(),
                parameters: vec![0],
                receiver: false,
                result: Type::Scalar(Scalar::Usize),
                locals: vec![Local {
                    name: "array".into(),
                    ty: layout.clone(),
                    mutable: false,
                    drop: None,
                }],
                body: Block {
                    statements: vec![Statement::Return(Expression {
                        kind: ExpressionKind::CellArrayLength(Box::new(array.clone())),
                        ty: Type::Scalar(Scalar::Usize),
                        span,
                    })],
                    locals: vec![],
                    returns: true,
                },
            }],
        };
        let included = BTreeSet::from([0]);
        let summaries = infer(&program, &included);
        let certificate = Certificate {
            function: 0,
            ordinal: 0,
        };
        assert!(verify(&program, &included, &summaries, certificate));
        let forged = Certificate {
            ordinal: 1,
            ..certificate
        };
        assert!(!verify(&program, &included, &summaries, forged));
        assert!(!verify(&program, &BTreeSet::new(), &summaries, certificate));
        program.functions[0].body.statements[0] = Statement::Return(array);
        program.functions[0].result = layout;
        assert!(!verify(&program, &included, &summaries, certificate));
    }
}
