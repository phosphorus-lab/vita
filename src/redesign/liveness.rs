//! Shortens ownership of Checked IR slots after their last possible use.

use super::{empty_block, expression, unit};
use crate::ir::{
    Binary, Block, CellProjection, CellReceiver, Expression, ExpressionKind, Function, PrimitiveOp,
    Scalar, Statement, Type,
};
use std::collections::BTreeSet;

type Live = BTreeSet<usize>;

pub(super) fn prune(function: &mut Function) {
    let tracked: Live = function
        .locals
        .iter()
        .enumerate()
        .filter_map(|(id, local)| {
            matches!(
                local.ty,
                Type::Scalar(Scalar::Str | Scalar::Octets)
                    | Type::Cell(_)
                    | Type::CellArray(..)
                    | Type::CellRecord { .. }
                    | Type::CellEnum { .. }
            )
            .then_some(id)
        })
        .filter(|id| {
            function
                .parameters
                .iter()
                .position(|parameter| parameter == id)
                .is_none_or(|ordinal| function.consumes_octet_parameter(ordinal))
        })
        .collect();
    let pass = Pass {
        tracked: &tracked,
        rewrite: true,
    };
    pass.block(&mut function.body, Live::new(), &Jumps::default());
}

#[derive(Default)]
struct Jumps {
    stop: Live,
    next: Live,
}

#[derive(Clone, Copy)]
struct Pass<'a> {
    tracked: &'a Live,
    rewrite: bool,
}

impl Pass<'_> {
    fn next_use(self, local: usize, mut live: Live) -> Live {
        if self.tracked.contains(&local) {
            live.insert(local);
        }
        live
    }

    fn edge(self, block: &mut Block, available: &Live, needed: &Live) {
        if self.rewrite {
            block.statements.splice(
                0..0,
                available
                    .difference(needed)
                    .copied()
                    .map(Statement::ReleaseCell),
            );
        }
    }

    fn block(self, block: &mut Block, mut live: Live, jumps: &Jumps) -> Live {
        let mut releases = Vec::new();
        for (index, statement) in block.statements.iter_mut().enumerate().rev() {
            let (before, release) = self.statement(statement, live, jumps);
            if self.rewrite && !release.is_empty() {
                releases.push((index, release));
            }
            live = before;
        }
        for (index, release) in releases {
            block.statements.splice(
                index + 1..index + 1,
                release.into_iter().rev().map(Statement::ReleaseCell),
            );
        }
        live
    }

    fn definition(self, local: usize, mut live: Live) -> (Live, Live) {
        let release = if !live.remove(&local) && self.tracked.contains(&local) {
            Live::from([local])
        } else {
            Live::new()
        };
        (live, release)
    }

    fn statement(self, statement: &mut Statement, live: Live, jumps: &Jumps) -> (Live, Live) {
        let before = match statement {
            Statement::Initialize { local, value } | Statement::Assign { local, value } => {
                let (live, release) = self.definition(*local, live);
                return (self.expr(value, live, jumps), release);
            }
            Statement::CellUpdate { local, value, .. } => {
                let (release, live) = self.update(*local, live);
                let before = self.expr(value, live, jumps);
                return (self.next_use(*local, before), release);
            }
            Statement::CellPathUpdate {
                local, path, value, ..
            }
            | Statement::CellPathRebind {
                local, path, value, ..
            } => {
                let (release, live) = self.update(*local, live);
                let live = self.expr(value, live, jumps);
                let before = self.path(path, live, jumps);
                return (self.next_use(*local, before), release);
            }
            Statement::CellArrayUpdate {
                local,
                index,
                value,
                ..
            } => {
                let (release, live) = self.update(*local, live);
                let live = self.expr(value, live, jumps);
                let before = self.expr(index, live, jumps);
                return (self.next_use(*local, before), release);
            }
            Statement::Return(value) => self.expr(value, Live::new(), jumps),
            Statement::Evaluate(value) | Statement::Print { value, .. } => {
                self.expr(value, live, jumps)
            }
            Statement::If {
                condition,
                then_block,
                else_block,
            } => {
                let yes = self.block(then_block, live.clone(), jumps);
                let no = self.block(else_block, live, jumps);
                let either = &yes | &no;
                self.edge(then_block, &either, &yes);
                self.edge(else_block, &either, &no);
                self.expr(condition, either, jumps)
            }
            Statement::Match { value, arms } => {
                let inputs: Vec<_> = arms
                    .iter_mut()
                    .map(|arm| {
                        let mut input = self.block(&mut arm.body, live.clone(), jumps);
                        for &binding in arm.bindings.iter().flatten() {
                            if !input.remove(&binding)
                                && self.rewrite
                                && self.tracked.contains(&binding)
                            {
                                arm.body
                                    .statements
                                    .insert(0, Statement::ReleaseCell(binding));
                            }
                        }
                        input
                    })
                    .collect();
                let any = inputs.iter().flatten().copied().collect();
                for (arm, input) in arms.iter_mut().zip(inputs) {
                    self.edge(&mut arm.body, &any, &input);
                }
                self.expr(value, any, jumps)
            }
            Statement::Block(block) => self.block(block, live, jumps),
            Statement::For {
                start, end, body, ..
            } => {
                let head = self.loop_body(body, &live, true);
                let release = &head - &live;
                let live = self.expr(end, head, jumps);
                return (self.expr(start, live, jumps), release);
            }
            Statement::While {
                condition, body, ..
            } => {
                let head = self.while_head(condition, body, &live, jumps);
                let needed = self.block(
                    body,
                    head.clone(),
                    &Jumps {
                        stop: live.clone(),
                        next: head.clone(),
                    },
                );
                let either = &needed | &live;
                let release = &either - &live;
                self.edge(body, &either, &needed);
                return (self.expr(condition, either, jumps), release);
            }
            Statement::Loop { body, breaks, .. } => {
                let head = self.loop_body(body, &live, false);
                let release = if *breaks { &head - &live } else { Live::new() };
                return (head, release);
            }
            Statement::Break => jumps.stop.clone(),
            Statement::Continue => jumps.next.clone(),
            Statement::ReleaseCell(_) => live,
            Statement::Drop(_) | Statement::SetField { .. } | Statement::Store { .. } => {
                unreachable!("legacy-only statement in redesign Checked IR")
            }
        };
        (before, Live::new())
    }

    fn path(self, path: &mut [CellProjection], mut live: Live, jumps: &Jumps) -> Live {
        for projection in path.iter_mut().rev() {
            if let CellProjection::Index(index) = projection {
                live = self.expr(index, live, jumps);
            }
        }
        live
    }

    fn update(self, local: usize, live: Live) -> (Live, Live) {
        let before = self.next_use(local, live.clone());
        (&before - &live, before)
    }

    fn loop_body(self, body: &mut Block, out: &Live, can_skip: bool) -> Live {
        let analysis = Self {
            rewrite: false,
            ..self
        };
        let mut head = Live::new();
        loop {
            let live = analysis.block(
                body,
                head.clone(),
                &Jumps {
                    stop: out.clone(),
                    next: head.clone(),
                },
            );
            let newer = if can_skip { &live | out } else { live };
            if newer == head {
                self.block(
                    body,
                    head.clone(),
                    &Jumps {
                        stop: out.clone(),
                        next: head.clone(),
                    },
                );
                return head;
            }
            head = newer;
        }
    }

    fn while_head(
        self,
        condition: &mut Expression,
        body: &mut Block,
        out: &Live,
        jumps: &Jumps,
    ) -> Live {
        let analysis = Self {
            rewrite: false,
            ..self
        };
        let mut head = Live::new();
        loop {
            let live = analysis.block(
                body,
                head.clone(),
                &Jumps {
                    stop: out.clone(),
                    next: head.clone(),
                },
            );
            let newer = analysis.expr(condition, &live | out, jumps);
            if newer == head {
                return head;
            }
            head = newer;
        }
    }

    fn release_after(self, value: &mut Expression, locals: Live) {
        if self.rewrite && !locals.is_empty() {
            let span = value.span;
            let ty = value.ty.clone();
            let inner = Box::new(std::mem::replace(value, unit(span)));
            *value = expression(
                ty,
                ExpressionKind::ReleaseCells {
                    value: inner,
                    locals: locals.into_iter().rev().collect(),
                },
                span,
            );
        }
    }

    fn expr(self, value: &mut Expression, live: Live, jumps: &Jumps) -> Live {
        match &mut value.kind {
            ExpressionKind::Local(local) => {
                let before = self.next_use(*local, live.clone());
                self.release_after(value, &before - &live);
                before
            }
            ExpressionKind::CellNew(inner)
            | ExpressionKind::CTextCall { value: inner, .. }
            | ExpressionKind::CellRead(inner)
            | ExpressionKind::UnwrapResult(inner)
            | ExpressionKind::CellArrayLength(inner)
            | ExpressionKind::CheckedNegate(inner)
            | ExpressionKind::Not(inner)
            | ExpressionKind::CellAccess { cell: inner, .. }
            | ExpressionKind::CellGrant(inner)
            | ExpressionKind::CellRecordField {
                receiver: inner, ..
            } => self.expr(inner, live, jumps),
            ExpressionKind::CheckArrayLength {
                array,
                length: index,
                ..
            }
            | ExpressionKind::CellArrayIndex { array, index }
            | ExpressionKind::CheckedBinary {
                left: array,
                right: index,
                ..
            }
            | ExpressionKind::Compare {
                left: array,
                right: index,
                ..
            } => {
                let live = self.expr(index, live, jumps);
                self.expr(array, live, jumps)
            }
            ExpressionKind::Logical {
                operation,
                left,
                right,
            } => {
                let operation = *operation;
                let span = value.span;
                if self.rewrite {
                    let boolean = expression(
                        Type::Scalar(crate::ir::Scalar::Bool),
                        ExpressionKind::Boolean(operation == Binary::Or),
                        span,
                    );
                    let left = std::mem::replace(left, Box::new(unit(span)));
                    let right = std::mem::replace(right, Box::new(unit(span)));
                    let (then_value, else_value) = if operation == Binary::Or {
                        (Box::new(boolean), right)
                    } else {
                        (right, Box::new(boolean))
                    };
                    value.kind = ExpressionKind::IfValue {
                        condition: left,
                        then_block: empty_block(),
                        then_value,
                        else_block: empty_block(),
                        else_value,
                    };
                    return self.expr(value, live, jumps);
                }
                let rhs = self.expr(right, live.clone(), jumps);
                self.expr(left, &rhs | &live, jumps)
            }
            ExpressionKind::CellArraySlice {
                array, start, end, ..
            } => {
                let live = self.expr(end, live, jumps);
                let live = self.expr(start, live, jumps);
                self.expr(array, live, jumps)
            }
            ExpressionKind::BlockValue { block, value } => {
                let live = self.expr(value, live, jumps);
                self.block(block, live, jumps)
            }
            ExpressionKind::IfValue {
                condition,
                then_block,
                then_value,
                else_block,
                else_value,
            } => {
                let yes = self.expr(then_value, live.clone(), jumps);
                let yes = self.block(then_block, yes, jumps);
                let no = self.expr(else_value, live, jumps);
                let no = self.block(else_block, no, jumps);
                let either = &yes | &no;
                self.edge(then_block, &either, &yes);
                self.edge(else_block, &either, &no);
                self.expr(condition, either, jumps)
            }
            ExpressionKind::Primitive {
                op: PrimitiveOp::ArrayRepeat,
                args,
            } => {
                let [count, seed] = args.as_mut_slice() else {
                    unreachable!("checked array repeat operands");
                };
                let analysis = Self {
                    rewrite: false,
                    ..self
                };
                let mut head = live.clone();
                loop {
                    let before_seed = analysis.expr(seed, head.clone(), jumps);
                    let next = &before_seed | &live;
                    if next == head {
                        break;
                    }
                    head = next;
                }
                self.expr(seed, head.clone(), jumps);
                let before = self.expr(count, head.clone(), jumps);
                self.release_after(value, &head - &live);
                before
            }
            ExpressionKind::CellArrayNew(elements)
            | ExpressionKind::CellRecordNew(elements)
            | ExpressionKind::Parallel { args: elements, .. }
            | ExpressionKind::Time { args: elements, .. }
            | ExpressionKind::Sync { args: elements }
            | ExpressionKind::Primitive { args: elements, .. }
            | ExpressionKind::Storage { args: elements, .. }
            | ExpressionKind::Variant {
                values: elements, ..
            }
            | ExpressionKind::Call {
                arguments: elements,
                ..
            } => elements
                .iter_mut()
                .rev()
                .fold(live, |live, inner| self.expr(inner, live, jumps)),
            ExpressionKind::CellMethodCall {
                callee,
                receiver,
                arguments,
                ..
            } => {
                let mut staged = |mut live: Live| {
                    if let crate::ir::ReceiverCallee::Staged { binding, body } = callee {
                        let needed = self.next_use(*binding, live);
                        live = self.expr(body, needed, jumps);
                        live.remove(binding);
                    }
                    live
                };
                match receiver {
                    CellReceiver::Place { local, path } => {
                        let needed = self.next_use(*local, live.clone());
                        let release = &needed - &live;
                        let needed = staged(needed);
                        let before = arguments
                            .iter_mut()
                            .rev()
                            .fold(needed, |live, inner| self.expr(inner, live, jumps));
                        let before = self.path(path, before, jumps);
                        let before = self.next_use(*local, before);
                        self.release_after(value, release);
                        before
                    }
                    CellReceiver::Value(receiver) => {
                        let live = staged(live);
                        let before = arguments
                            .iter_mut()
                            .rev()
                            .fold(live, |live, inner| self.expr(inner, live, jumps));
                        self.expr(receiver, before, jumps)
                    }
                }
            }
            ExpressionKind::ReleaseCells { value, .. } => self.expr(value, live, jumps),
            ExpressionKind::Integer(_)
            | ExpressionKind::Text(_)
            | ExpressionKind::ReadInput { .. }
            | ExpressionKind::ThreadCount
            | ExpressionKind::Boolean(_)
            | ExpressionKind::Unit => live,
            _ => unreachable!("legacy-only expression in redesign Checked IR"),
        }
    }
}
