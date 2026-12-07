//! Check whether the entry planet can use a private managed map representation.
//!
//! Other planets can use objects built with the legacy map ABI. Checked IR
//! names every Vita call target, including workers, methods and destructors.
//! Closure captures become ordinary parameters. If every call crossing into
//! or out of the entry planet uses stable argument and result representations,
//! no compact map (or compact leaf) can reach another planet's runtime.
//
// Keep the exhaustive matches in this module so adding an IR operation with a
// new way to call outside the unit requires checking that boundary here.

use vita_core::ir::{
    Block, CellProjection, CellReceiver, Expression, ExpressionKind, Function, Program,
    ReceiverCallee, Statement, Type,
};

pub(super) fn entry_is_isolated(program: &Program, owners: &[String]) -> bool {
    let entry_owner = &owners[program.entry];
    let boundary_safe: Vec<_> = program.functions.iter().map(signature_is_safe).collect();
    program
        .functions
        .iter()
        .zip(owners)
        .all(|(function, owner)| {
            let can_reference = |callee: usize| {
                (owner == entry_owner) == (&owners[callee] == entry_owner) || boundary_safe[callee]
            };
            function
                .locals
                .iter()
                .filter_map(|local| local.drop)
                .all(can_reference)
                && block(&function.body, &can_reference)
        })
}

pub(super) fn recursive_functions(program: &Program) -> Vec<bool> {
    let graph: Vec<_> = program
        .functions
        .iter()
        .map(|function| {
            let targets = std::cell::RefCell::new(
                function
                    .locals
                    .iter()
                    .filter_map(|local| local.drop)
                    .collect::<Vec<_>>(),
            );
            block(&function.body, &|callee| {
                targets.borrow_mut().push(callee);
                true
            });
            let mut targets = targets.into_inner();
            targets.sort_unstable();
            targets.dedup();
            targets
        })
        .collect();
    let mut recursive = vec![false; graph.len()];
    for component in vita_core::call_components::callee_first(&graph) {
        if component.len() > 1 || graph[component[0]].contains(&component[0]) {
            for member in component {
                recursive[member] = true;
            }
        }
    }
    recursive
}

fn signature_is_safe(function: &Function) -> bool {
    // Receiver methods also return the receiver's potentially replaced value.
    // Its type is covered by the first parameter's check.
    stable_value(&function.result)
        && function
            .parameters
            .iter()
            .all(|&local| stable_value(&function.locals[local].ty))
}

fn stable_value(ty: &Type) -> bool {
    // Scalar cells retain their existing ABI. Legacy value aggregates and
    // slices contain only scalar values, which cannot carry managed maps.
    match ty {
        Type::Scalar(_)
        | Type::Cell(_)
        | Type::Array(..)
        | Type::Slice(..)
        | Type::Struct { .. }
        | Type::Enum { .. }
        | Type::Unit => true,
        Type::CellArray(..)
        | Type::CellRecord { .. }
        | Type::CellEnum { .. }
        | Type::CellNominal(_)
        | Type::Param { .. } => false,
    }
}

fn block(body: &Block, can_reference: &impl Fn(usize) -> bool) -> bool {
    let e = |value| expression(value, can_reference);
    let b = |body| block(body, can_reference);
    body.statements.iter().all(|statement| match statement {
        Statement::Initialize { value, .. }
        | Statement::Assign { value, .. }
        | Statement::CellUpdate { value, .. }
        | Statement::SetField { value, .. }
        | Statement::Return(value)
        | Statement::Evaluate(value)
        | Statement::Print { value, .. } => e(value),
        Statement::CellPathUpdate { path, value, .. }
        | Statement::CellPathRebind { path, value, .. } => {
            projections(path, can_reference) && e(value)
        }
        Statement::CellArrayUpdate { index, value, .. } => e(index) && e(value),
        Statement::Store {
            slice,
            index,
            value,
            ..
        } => e(slice) && e(index) && e(value),
        Statement::If {
            condition,
            then_block,
            else_block,
        } => e(condition) && b(then_block) && b(else_block),
        Statement::For {
            start, end, body, ..
        } => e(start) && e(end) && b(body),
        Statement::While {
            condition, body, ..
        } => e(condition) && b(body),
        Statement::Loop { body, .. } | Statement::Block(body) => b(body),
        Statement::Match { value, arms } => e(value) && arms.iter().all(|arm| b(&arm.body)),
        Statement::Break | Statement::Continue | Statement::Drop(_) | Statement::ReleaseCell(_) => {
            true
        }
    })
}

fn projections(path: &[CellProjection], can_reference: &impl Fn(usize) -> bool) -> bool {
    path.iter().all(|projection| match projection {
        CellProjection::Field(_) => true,
        CellProjection::Index(index) => expression(index, can_reference),
    })
}

fn expression(expr: &Expression, can_reference: &impl Fn(usize) -> bool) -> bool {
    let e = |value: &Expression| expression(value, can_reference);
    let b = |body| block(body, can_reference);
    match &expr.kind {
        ExpressionKind::Parallel { function, args }
        | ExpressionKind::Call {
            function,
            arguments: args,
        } => can_reference(*function) && args.iter().all(e),
        ExpressionKind::CellMethodCall {
            callee,
            receiver,
            arguments,
            ..
        } => {
            let receiver_is_safe = match receiver {
                CellReceiver::Place { path, .. } => projections(path, can_reference),
                CellReceiver::Value(value) => e(value),
            };
            receiver_is_safe
                && arguments.iter().all(e)
                && match callee {
                    ReceiverCallee::Function(function) => can_reference(*function),
                    ReceiverCallee::Staged { body, .. } => e(body),
                    // The adapter sends contiguous numeric elements and their
                    // count to C. The Vita map stays inside the calling unit.
                    ReceiverCallee::CBuffer { .. } => true,
                }
        }
        ExpressionKind::Primitive { args, .. }
        | ExpressionKind::Storage { args, .. }
        | ExpressionKind::Sync { args }
        | ExpressionKind::Time { args, .. }
        | ExpressionKind::CellRecordNew(args)
        | ExpressionKind::CellArrayNew(args)
        | ExpressionKind::Array(args)
        | ExpressionKind::Construct(args)
        | ExpressionKind::Variant { values: args, .. } => args.iter().all(e),
        ExpressionKind::ReleaseCells { value, .. }
        | ExpressionKind::CellRecordField {
            receiver: value, ..
        }
        | ExpressionKind::UnwrapResult(value)
        | ExpressionKind::CellArrayLength(value)
        | ExpressionKind::CellNew(value)
        | ExpressionKind::CellRead(value)
        | ExpressionKind::CTextCall { value, .. }
        | ExpressionKind::CellAccess { cell: value, .. }
        | ExpressionKind::CellGrant(value)
        | ExpressionKind::Length(value)
        | ExpressionKind::Field { base: value, .. }
        | ExpressionKind::Try(value, _)
        | ExpressionKind::CheckedNegate(value)
        | ExpressionKind::Not(value) => e(value),
        ExpressionKind::CheckArrayLength {
            array,
            length: index,
            ..
        }
        | ExpressionKind::CellArrayIndex { array, index }
        | ExpressionKind::IndexChecked {
            slice: array,
            index,
        }
        | ExpressionKind::IndexProven {
            slice: array,
            index,
        } => e(array) && e(index),
        ExpressionKind::CellArraySlice {
            array, start, end, ..
        } => e(array) && e(start) && e(end),
        ExpressionKind::CheckedBinary { left, right, .. }
        | ExpressionKind::BinaryProven { left, right, .. }
        | ExpressionKind::Compare { left, right, .. }
        | ExpressionKind::Logical { left, right, .. } => e(left) && e(right),
        ExpressionKind::BlockValue { block, value } => b(block) && e(value),
        ExpressionKind::IfValue {
            condition,
            then_block,
            then_value,
            else_block,
            else_value,
        } => e(condition) && b(then_block) && e(then_value) && b(else_block) && e(else_value),
        ExpressionKind::ThreadCount
        | ExpressionKind::ReadInput { .. }
        | ExpressionKind::Integer(_)
        | ExpressionKind::Text(_)
        | ExpressionKind::Boolean(_)
        | ExpressionKind::Unit
        | ExpressionKind::Local(_)
        | ExpressionKind::Move(_)
        | ExpressionKind::SharedSlice(_)
        | ExpressionKind::MutableSlice(_)
        | ExpressionKind::IncrementProven(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vita_core::diagnostic::Span;
    use vita_core::ir::{Local, Scalar};

    fn expr(ty: Type, kind: ExpressionKind) -> Expression {
        Expression {
            ty,
            kind,
            span: Span::new(1, 1),
        }
    }

    fn fixture() -> (Program, [String; 3]) {
        let function = |name: &str| Function {
            name: name.into(),
            parameters: Vec::new(),
            receiver: false,
            result: Type::Unit,
            locals: Vec::new(),
            body: Block {
                statements: Vec::new(),
                locals: Vec::new(),
                returns: true,
            },
        };
        (
            Program {
                source_files: Vec::new(),
                structs: Vec::new(),
                functions: ["main", "local", "foreign"].map(function).into(),
                entry: 0,
            },
            ["app".into(), "app".into(), "lib".into()],
        )
    }

    fn call(function: usize, ty: Type) -> Statement {
        Statement::Evaluate(expr(
            ty,
            ExpressionKind::Call {
                function,
                arguments: Vec::new(),
            },
        ))
    }

    fn recursive_record() -> Type {
        Type::CellRecord {
            name: "Node".into(),
            fields: vec![("child".into(), Type::CellNominal("Node".into()))],
        }
    }

    #[test]
    fn allows_local_aggregate_calls_and_foreign_scalar_calls() {
        let (mut program, owners) = fixture();
        program.functions[1].result = recursive_record();
        program.functions[2].result = Type::Cell(Scalar::Str);
        program.functions[0].body.statements = vec![
            call(1, program.functions[1].result.clone()),
            call(2, program.functions[2].result.clone()),
        ];
        assert!(entry_is_isolated(&program, &owners));
    }

    #[test]
    fn rejects_foreign_map_results_and_callbacks_into_entry() {
        let (mut program, owners) = fixture();
        let ty = recursive_record();
        program.functions[2].result = ty.clone();
        program.functions[0]
            .body
            .statements
            .push(call(2, ty.clone()));
        assert!(!entry_is_isolated(&program, &owners));

        program.functions[0].body.statements.clear();
        program.functions[1].result = ty.clone();
        program.functions[2].body.statements.push(call(1, ty));
        assert!(!entry_is_isolated(&program, &owners));
    }

    #[test]
    fn rejects_cross_owner_destructors_and_nested_method_callbacks() {
        let (mut program, owners) = fixture();
        let ty = recursive_record();
        let local = Local {
            name: "node".into(),
            ty: ty.clone(),
            mutable: true,
            drop: Some(2),
        };
        program.functions[0].locals.push(local.clone());
        program.functions[2].locals.push(local);
        program.functions[2].parameters.push(0);
        program.functions[2].receiver = true;
        assert!(!entry_is_isolated(&program, &owners));

        program.functions[0].locals[0].drop = None;
        program.functions[0]
            .body
            .statements
            .push(Statement::Evaluate(expr(
                Type::Unit,
                ExpressionKind::BlockValue {
                    block: Block {
                        statements: vec![Statement::Evaluate(expr(
                            Type::Unit,
                            ExpressionKind::CellMethodCall {
                                callee: ReceiverCallee::Function(2),
                                receiver: CellReceiver::Place {
                                    local: 0,
                                    path: Vec::new(),
                                },
                                arguments: Vec::new(),
                                shared: false,
                            },
                        ))],
                        locals: Vec::new(),
                        returns: false,
                    },
                    value: Box::new(expr(Type::Unit, ExpressionKind::Unit)),
                },
            )));
        assert!(!entry_is_isolated(&program, &owners));
    }
}
