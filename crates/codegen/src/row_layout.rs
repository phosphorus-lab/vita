//! Trace nested indexed writes back to their array construction sites. This is
//! a layout preference: every reader must accept every managed representation.
use super::{dense_array::word_local, dense_count::increment};
use std::collections::{BTreeMap, BTreeSet};
use vita_core::diagnostic::Span;
use vita_core::ir::{
    Block, CellProjection, Expression, ExpressionKind as E, PrimitiveOp, Program, Statement as S,
    Type,
};

#[derive(Clone, Copy, Ord, PartialOrd, Eq, PartialEq)]
enum Source {
    Local(usize, usize),
    Return(usize),
    Site(usize, Span),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Leaves {
    Short,
    Long,
}

#[derive(Default)]
struct Flow {
    inputs: BTreeMap<Source, BTreeSet<Source>>,
    writes: Vec<(Source, Leaves)>,
}

pub(super) fn written_rows(program: &Program) -> BTreeMap<(usize, Span), Leaves> {
    let mut graph = Flow::default();
    for (function_id, function) in program.functions.iter().enumerate() {
        graph.block(program, function_id, &function.body, None);
    }
    let mut seen = BTreeSet::new();
    let mut sites = BTreeMap::new();
    while let Some((source, leaves)) = graph.writes.pop() {
        if seen.insert((source, leaves)) {
            if let Source::Site(function_id, span) = source {
                sites
                    .entry((function_id, span))
                    .and_modify(|size: &mut Leaves| *size = (*size).min(leaves))
                    .or_insert(leaves);
            } else if let Some(inputs) = graph.inputs.get(&source) {
                graph
                    .writes
                    .extend(inputs.iter().map(|source| (*source, leaves)));
            }
        }
    }
    sites
}

impl Flow {
    fn block(
        &mut self,
        program: &Program,
        function_id: usize,
        block: &Block,
        induction: Option<usize>,
    ) {
        for stmt in &block.statements {
            match stmt {
                S::Initialize { local, value } | S::Assign { local, value } => {
                    self.expr(
                        program,
                        function_id,
                        value,
                        Some(Source::Local(function_id, *local)),
                    );
                }
                S::Return(value) => self.expr(
                    program,
                    function_id,
                    value,
                    Some(Source::Return(function_id)),
                ),
                S::CellPathRebind {
                    local, path, value, ..
                }
                | S::CellPathUpdate {
                    local, path, value, ..
                } => {
                    if path
                        .iter()
                        .filter(|part| matches!(part, CellProjection::Index(_)))
                        .count()
                        >= 2
                    {
                        // Only contiguous fills on a stable destination merit large
                        // leaves. Keep sparse copy-on-write detachments bounded.
                        let sequential = matches!(path.last(), Some(CellProjection::Index(at))
                            if induction.is_some() && word_local(at) == induction)
                            && !block.locals.contains(local);
                        let leaves = if sequential {
                            Leaves::Long
                        } else {
                            Leaves::Short
                        };
                        self.writes
                            .push((Source::Local(function_id, *local), leaves));
                    }
                    self.expr(
                        program,
                        function_id,
                        value,
                        Some(Source::Local(function_id, *local)),
                    );
                }
                S::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    self.block(program, function_id, then_block, induction);
                    self.block(program, function_id, else_block, induction);
                }
                S::Match { arms, .. } => {
                    for arm in arms {
                        self.block(program, function_id, &arm.body, induction);
                    }
                }
                S::For { index, body, .. } => self.block(program, function_id, body, Some(*index)),
                S::While { body, .. } | S::Loop { body, .. } => self.block(
                    program,
                    function_id,
                    body,
                    body.statements.last().and_then(increment),
                ),
                S::Block(body) => self.block(program, function_id, body, induction),
                S::Evaluate(value) | S::Print { value, .. } => {
                    self.expr(program, function_id, value, None)
                }
                _ => {}
            }
        }
    }

    fn expr(
        &mut self,
        program: &Program,
        function_id: usize,
        expr: &Expression,
        destination: Option<Source>,
    ) {
        let mut edge = |source| {
            if let Some(destination) = destination {
                self.inputs.entry(destination).or_default().insert(source);
            }
        };
        match &expr.kind {
            E::Local(slot) if matches!(expr.ty, Type::CellArray(..)) => {
                edge(Source::Local(function_id, *slot))
            }
            E::Call {
                function,
                arguments,
            } => {
                if matches!(expr.ty, Type::CellArray(..)) {
                    edge(Source::Return(*function));
                }
                for (arg, slot) in arguments
                    .iter()
                    .zip(&program.functions[*function].parameters)
                {
                    self.expr(
                        program,
                        function_id,
                        arg,
                        Some(Source::Local(*function, *slot)),
                    );
                }
            }
            E::CellAccess { cell, .. }
            | E::ReleaseCells { value: cell, .. }
            | E::CellArrayIndex { array: cell, .. }
            | E::CellArraySlice { array: cell, .. }
            | E::CheckArrayLength { array: cell, .. } => {
                self.expr(program, function_id, cell, destination)
            }
            E::BlockValue { block, value } => {
                self.block(program, function_id, block, None);
                self.expr(program, function_id, value, destination);
            }
            E::IfValue {
                then_block,
                then_value,
                else_block,
                else_value,
                ..
            } => {
                self.block(program, function_id, then_block, None);
                self.expr(program, function_id, then_value, destination);
                self.block(program, function_id, else_block, None);
                self.expr(program, function_id, else_value, destination);
            }
            E::CellArrayNew(elements) => {
                edge(Source::Site(function_id, expr.span));
                for row in elements
                    .iter()
                    .filter(|e| matches!(e.ty, Type::CellArray(..)))
                {
                    self.expr(program, function_id, row, destination);
                }
            }
            E::Primitive {
                op: PrimitiveOp::ArrayRepeat,
                args,
            } => {
                edge(Source::Site(function_id, expr.span));
                if matches!(args[1].ty, Type::CellArray(..)) {
                    self.expr(program, function_id, &args[1], destination);
                }
            }
            _ => {}
        }
    }
}
