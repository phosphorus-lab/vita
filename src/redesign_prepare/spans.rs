use crate::diagnostic::Span;
use crate::ir::{Block, Expression, ExpressionKind, Statement};

pub(super) fn remap_block(block: &mut Block, remap: &impl Fn(&mut Span)) {
    for statement in &mut block.statements {
        match statement {
            Statement::SetField { value, span, .. } => {
                remap(span);
                remap_expression(value, remap);
            }
            Statement::Initialize { value, .. }
            | Statement::Assign { value, .. }
            | Statement::CellUpdate { value, .. }
            | Statement::Return(value)
            | Statement::Evaluate(value)
            | Statement::Print { value, .. } => remap_expression(value, remap),
            Statement::CellPathUpdate {
                path, value, span, ..
            }
            | Statement::CellPathRebind {
                path, value, span, ..
            } => {
                remap(span);
                for projection in path {
                    if let crate::ir::CellProjection::Index(index) = projection {
                        remap_expression(index, remap);
                    }
                }
                remap_expression(value, remap);
            }
            Statement::CellArrayUpdate {
                index, value, span, ..
            } => {
                remap(span);
                remap_expression(index, remap);
                remap_expression(value, remap);
            }
            Statement::Store {
                slice,
                index,
                value,
                span,
                ..
            } => {
                remap(span);
                remap_expression(slice, remap);
                remap_expression(index, remap);
                remap_expression(value, remap);
            }
            Statement::If {
                condition,
                then_block,
                else_block,
            } => {
                remap_expression(condition, remap);
                remap_block(then_block, remap);
                remap_block(else_block, remap);
            }
            Statement::For {
                start,
                end,
                body,
                span,
                ..
            } => {
                remap(span);
                remap_expression(start, remap);
                remap_expression(end, remap);
                remap_block(body, remap);
            }
            Statement::While {
                condition,
                body,
                span,
                ..
            } => {
                remap(span);
                remap_expression(condition, remap);
                remap_block(body, remap);
            }
            Statement::Loop { body, span, .. } => {
                remap(span);
                remap_block(body, remap);
            }
            Statement::Block(body) => remap_block(body, remap),
            Statement::Match { value, arms } => {
                remap_expression(value, remap);
                for arm in arms {
                    remap_block(&mut arm.body, remap);
                }
            }
            Statement::Break
            | Statement::Continue
            | Statement::Drop(_)
            | Statement::ReleaseCell(_) => {}
        }
    }
}

fn remap_expression(expression: &mut Expression, remap: &impl Fn(&mut Span)) {
    remap(&mut expression.span);
    match &mut expression.kind {
        ExpressionKind::CellMethodCall {
            callee,
            receiver,
            arguments,
            ..
        } => {
            match receiver {
                crate::ir::CellReceiver::Value(value) => remap_expression(value, remap),
                crate::ir::CellReceiver::Place { path, .. } => {
                    for projection in path {
                        if let crate::ir::CellProjection::Index(index) = projection {
                            remap_expression(index, remap);
                        }
                    }
                }
            }
            for argument in arguments {
                remap_expression(argument, remap);
            }
            if let crate::ir::ReceiverCallee::Staged { body, .. } = callee {
                remap_expression(body, remap);
            }
        }

        ExpressionKind::BlockValue { block, value } => {
            remap_block(block, remap);
            remap_expression(value, remap);
        }
        ExpressionKind::IfValue {
            condition,
            then_block,
            then_value,
            else_block,
            else_value,
        } => {
            remap_expression(condition, remap);
            remap_block(then_block, remap);
            remap_expression(then_value, remap);
            remap_block(else_block, remap);
            remap_expression(else_value, remap);
        }
        ExpressionKind::Parallel { args: values, .. }
        | ExpressionKind::Time { args: values, .. }
        | ExpressionKind::Sync { args: values }
        | ExpressionKind::Primitive { args: values, .. }
        | ExpressionKind::Storage { args: values, .. }
        | ExpressionKind::CellRecordNew(values)
        | ExpressionKind::CellArrayNew(values)
        | ExpressionKind::Array(values)
        | ExpressionKind::Construct(values)
        | ExpressionKind::Variant { values, .. }
        | ExpressionKind::Call {
            arguments: values, ..
        } => values
            .iter_mut()
            .for_each(|value| remap_expression(value, remap)),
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
        | ExpressionKind::Not(value) => remap_expression(value, remap),
        ExpressionKind::CheckArrayLength {
            array,
            length: index,
            ..
        }
        | ExpressionKind::CellArrayIndex { array, index } => {
            remap_expression(array, remap);
            remap_expression(index, remap);
        }
        ExpressionKind::CellArraySlice {
            array, start, end, ..
        } => {
            remap_expression(array, remap);
            remap_expression(start, remap);
            remap_expression(end, remap);
        }
        ExpressionKind::IndexChecked { slice, index }
        | ExpressionKind::IndexProven { slice, index } => {
            remap_expression(slice, remap);
            remap_expression(index, remap);
        }
        ExpressionKind::CheckedBinary { left, right, .. }
        | ExpressionKind::BinaryProven { left, right, .. }
        | ExpressionKind::Compare { left, right, .. }
        | ExpressionKind::Logical { left, right, .. } => {
            remap_expression(left, remap);
            remap_expression(right, remap);
        }
        ExpressionKind::Integer(_)
        | ExpressionKind::Text(_)
        | ExpressionKind::ReadInput { .. }
        | ExpressionKind::Boolean(_)
        | ExpressionKind::Unit
        | ExpressionKind::Local(_)
        | ExpressionKind::Move(_)
        | ExpressionKind::SharedSlice(_)
        | ExpressionKind::MutableSlice(_)
        | ExpressionKind::IncrementProven(_)
        | ExpressionKind::ThreadCount => {}
    }
}
