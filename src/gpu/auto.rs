//! Derive and replay the `gpu-pointwise/v1` eligibility certificate from Checked
//! IR. Integer induction, indexing, and ordinary ownership updates remain host
//! operations. The worker receives only snapshotted scalar values.
use super::{Target, parse_target};
use crate::diagnostic::Span;
use crate::ir::{
    Binary, Block, CellProjection, Expression, ExpressionKind, Function, Local, Scalar, Statement,
    Type,
};

pub(crate) struct AutoGpu {
    target: Target,
    architecture: String,
    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        target_endian = "little"
    ))]
    artifacts: std::sync::Mutex<std::collections::BTreeMap<String, Vec<u8>>>,
}

impl AutoGpu {
    pub(crate) fn parse(specification: &str) -> Result<Self, String> {
        let (target, architecture) = specification
            .split_once(':')
            .ok_or_else(|| "GPU offload expects nvidia:sm_XX or amd:gfxXXX".to_string())?;
        Ok(Self {
            target: parse_target(target, architecture)?,
            architecture: architecture.to_owned(),
            #[cfg(all(
                target_os = "linux",
                target_pointer_width = "64",
                target_endian = "little"
            ))]
            artifacts: std::sync::Mutex::new(std::collections::BTreeMap::new()),
        })
    }

    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        target_endian = "little"
    ))]
    pub(crate) fn execute(
        &self,
        worker: &Function,
        inputs: &[Vec<u8>],
        count: usize,
        result: &mut [u8],
    ) -> Result<(), String> {
        let code = super::emit_worker(worker, self.target)?;
        let extension = if self.target == Target::Nvidia {
            "ptx"
        } else {
            "hsaco"
        };
        // Stage each launch in a temporary directory. Retain the compiled
        // bytes in memory so an explicit guest process exit leaves no cached
        // device artifacts on disk.
        let staging = crate::incremental::TempDir::new(&std::env::temp_dir())?;
        let artifact = staging.0.join(format!("worker.{extension}"));
        let mut cache = self
            .artifacts
            .lock()
            .map_err(|_| "GPU artifact cache unavailable".to_string())?;
        if let Some(bytes) = cache.get(&code.ir) {
            std::fs::write(&artifact, bytes).map_err(|error| error.to_string())?;
        } else {
            super::compile_device(&code.ir, self.target, &self.architecture, &artifact)?;
            let bytes = std::fs::read(&artifact).map_err(|error| error.to_string())?;
            cache.insert(code.ir, bytes);
        }
        drop(cache);
        super::launch_artifact(self.target, &artifact, inputs, count, result)
    }

    #[cfg(not(all(
        target_os = "linux",
        target_pointer_width = "64",
        target_endian = "little"
    )))]
    pub(crate) fn execute(
        &self,
        _: &Function,
        _: &[Vec<u8>],
        _: usize,
        _: &mut [u8],
    ) -> Result<(), String> {
        let _ = (self.target, &self.architecture);
        Err("GPU offload requires a 64-bit little-endian Linux host".into())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bound {
    Literal(usize),
    Scalar(usize),
    ArrayLength(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InputKind {
    Element,
    Broadcast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Input {
    pub slot: usize,
    pub scalar: Scalar,
    pub kind: InputKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Update {
    Fresh,
    Ordinary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub index: usize,
    pub output: usize,
    pub bound: Bound,
    pub update: Update,
    pub scalar: Scalar,
    pub inputs: Vec<Input>,
    pub worker: Function,
    /// Exact number of interpreter fuel ticks for each iteration and the
    /// terminal predicate evaluation.
    per_iteration: u64,
    final_condition: u64,
    pub final_span: Span,
}

const MIN_TRIP: usize = 1 << 16;

impl Plan {
    pub(crate) fn worth_launching(&self, count: usize) -> bool {
        count >= MIN_TRIP
    }

    pub(crate) fn fuel(&self, count: usize) -> Option<u64> {
        self.per_iteration
            .checked_mul(u64::try_from(count).ok()?)?
            .checked_add(self.final_condition)
    }

    pub(crate) fn verify(&self, condition: &Expression, body: &Block) -> bool {
        Self::derive(condition, body).as_ref() == Some(self)
    }

    pub(crate) fn derive(condition: &Expression, body: &Block) -> Option<Self> {
        if body.returns || !body.locals.is_empty() {
            return None;
        }
        let ExpressionKind::Compare {
            operation: Binary::Less,
            left,
            right,
        } = &condition.kind
        else {
            return None;
        };
        let index = index_read(left)?;
        let (bound, bound_ticks, final_span) = bound(right, index)?;
        let [
            write,
            Statement::CellUpdate {
                local,
                value: increment,
                shared: false,
            },
        ] = body.statements.as_slice()
        else {
            return None;
        };
        if *local != index || increment.ty != Type::Scalar(Scalar::Usize) {
            return None;
        }
        let ExpressionKind::CheckedBinary {
            operation: Binary::Add,
            left,
            right,
        } = &increment.kind
        else {
            return None;
        };
        if index_read(left) != Some(index)
            || right.ty != Type::Scalar(Scalar::Usize)
            || right.kind != ExpressionKind::Integer(1)
        {
            return None;
        }
        let (output, at, value, compound, update) = match write {
            Statement::CellPathRebind {
                local,
                path,
                value,
                dynamic_shape_depth: 0,
                shared: false,
                ..
            } => {
                let [CellProjection::Index(at)] = path.as_slice() else {
                    return None;
                };
                let ExpressionKind::CellNew(rhs) = &value.kind else {
                    return None;
                };
                (*local, at.as_ref(), rhs.as_ref(), None, Update::Fresh)
            }
            Statement::CellPathUpdate {
                local,
                path,
                value,
                compound,
                shared: false,
                ..
            } => {
                let [CellProjection::Index(at)] = path.as_slice() else {
                    return None;
                };
                (*local, at.as_ref(), value, *compound, Update::Ordinary)
            }
            Statement::CellArrayUpdate {
                local,
                index,
                value,
                compound,
                shared: false,
                ..
            } => (*local, index, value, *compound, Update::Ordinary),
            _ => return None,
        };
        if index_read(at) != Some(index) || output == index {
            return None;
        }
        let scalar = supported_scalar(&value.ty)?;
        let mut inputs = Vec::new();
        // Compound arithmetic snapshots the destination before evaluating the
        // RHS, as the interpreter does. Its checked operation is still ordered.
        let left = if let Some(operation) = compound {
            if !float_operation(operation) {
                return None;
            }
            Some(parameter(
                &mut inputs,
                Input {
                    slot: output,
                    scalar,
                    kind: InputKind::Element,
                },
                value.span,
            ))
        } else {
            None
        };
        let mut fuel = 0u64;
        let right = map_value(value, scalar, index, &mut inputs, &mut fuel)?;
        let mapped = match (compound, left) {
            (Some(operation), Some(left)) => {
                scalar_binary(scalar, operation, left, right, value.span)
            }
            _ => right,
        };
        // At least one buffer is necessary for the common device worker ABI.
        if inputs.is_empty() {
            return None;
        }
        let worker = Function {
            name: "#gpu-pointwise".into(),
            parameters: (0..inputs.len()).collect(),
            receiver: false,
            result: Type::Scalar(scalar),
            locals: inputs
                .iter()
                .enumerate()
                .map(|(i, input)| Local {
                    name: format!("input{i}"),
                    ty: Type::Scalar(input.scalar),
                    mutable: false,
                    drop: None,
                })
                .collect(),
            body: Block {
                statements: vec![Statement::Return(mapped)],
                locals: vec![],
                returns: true,
            },
        };
        let final_condition = 1 + 2 + bound_ticks;
        // One tick for the while body, two for the indexed destination,
        // an additional CellNew for a fresh rebind, plus four for i += 1.
        let per_iteration = final_condition + 1 + 2 + u64::from(update == Update::Fresh) + fuel + 4;
        Some(Self {
            index,
            output,
            bound,
            update,
            scalar,
            inputs,
            worker,
            per_iteration,
            final_condition,
            final_span,
        })
    }
}

fn index_read(expression: &Expression) -> Option<usize> {
    if expression.ty != Type::Scalar(Scalar::Usize) {
        return None;
    }
    let ExpressionKind::CellRead(cell) = &expression.kind else {
        return None;
    };
    if cell.ty != Type::Cell(Scalar::Usize) {
        return None;
    }
    let ExpressionKind::Local(local) = cell.kind else {
        return None;
    };
    Some(local)
}

fn bound(expression: &Expression, index: usize) -> Option<(Bound, u64, Span)> {
    if expression.ty != Type::Scalar(Scalar::Usize) {
        return None;
    }
    match &expression.kind {
        ExpressionKind::Integer(value) => Some((
            Bound::Literal(usize::try_from(*value).ok()?),
            1,
            expression.span,
        )),
        ExpressionKind::CellRead(cell) => {
            let local = index_read(expression)?;
            (local != index).then_some((Bound::Scalar(local), 2, cell.span))
        }
        ExpressionKind::CellArrayLength(array) => {
            let ExpressionKind::Local(local) = array.kind else {
                return None;
            };
            matches!(array.ty, Type::CellArray(..)).then_some((
                Bound::ArrayLength(local),
                2,
                array.span,
            ))
        }
        _ => None,
    }
}

fn supported_scalar(ty: &Type) -> Option<Scalar> {
    match ty {
        Type::Scalar(scalar @ (Scalar::Float(32) | Scalar::Float(64))) => Some(*scalar),
        _ => None,
    }
}

fn float_operation(operation: Binary) -> bool {
    // Device division characteristics vary by architecture. Keep automatic
    // dispatch to the IEEE rounded arithmetic common to both device backends.
    matches!(operation, Binary::Add | Binary::Subtract | Binary::Multiply)
}

fn parameter(inputs: &mut Vec<Input>, input: Input, span: Span) -> Expression {
    let slot = inputs
        .iter()
        .position(|existing| *existing == input)
        .unwrap_or_else(|| {
            inputs.push(input);
            inputs.len() - 1
        });
    Expression {
        ty: Type::Scalar(input.scalar),
        kind: ExpressionKind::Local(slot),
        span,
    }
}

fn map_value(
    value: &Expression,
    scalar: Scalar,
    index: usize,
    inputs: &mut Vec<Input>,
    fuel: &mut u64,
) -> Option<Expression> {
    if value.ty != Type::Scalar(scalar) {
        return None;
    }
    *fuel = fuel.checked_add(1)?;
    // Bound expression size keeps the compiler-side proof cheap and avoids
    // attempting to accelerate arbitrarily deep expression trees.
    if *fuel > 64 {
        return None;
    }
    let kind = match &value.kind {
        ExpressionKind::Integer(bits) => {
            let finite = match scalar {
                Scalar::Float(32) => f32::from_bits(*bits as u32).is_finite(),
                Scalar::Float(64) => f64::from_bits(*bits as u64).is_finite(),
                _ => unreachable!("supported auto GPU scalar"),
            };
            if !finite {
                return None;
            }
            ExpressionKind::Integer(*bits)
        }
        ExpressionKind::CellRead(cell) => {
            if cell.ty != Type::Cell(scalar) {
                return None;
            }
            *fuel += 1;
            let input = match &cell.kind {
                ExpressionKind::Local(slot) => Input {
                    slot: *slot,
                    scalar,
                    kind: InputKind::Broadcast,
                },
                ExpressionKind::CellArrayIndex { array, index: at } => {
                    let ExpressionKind::Local(slot) = array.kind else {
                        return None;
                    };
                    if !matches!(&array.ty, Type::CellArray(element, _) if **element == Type::Cell(scalar))
                        || index_read(at) != Some(index)
                    {
                        return None;
                    }
                    *fuel += 3; // array local and two ticks for index cell read
                    Input {
                        slot,
                        scalar,
                        kind: InputKind::Element,
                    }
                }
                _ => return None,
            };
            return Some(parameter(inputs, input, value.span));
        }
        ExpressionKind::CheckedNegate(operand) => ExpressionKind::CheckedNegate(Box::new(
            map_value(operand, scalar, index, inputs, fuel)?,
        )),
        ExpressionKind::CheckedBinary {
            operation,
            left,
            right,
        } if float_operation(*operation) => ExpressionKind::CheckedBinary {
            operation: *operation,
            left: Box::new(map_value(left, scalar, index, inputs, fuel)?),
            right: Box::new(map_value(right, scalar, index, inputs, fuel)?),
        },
        _ => return None,
    };
    Some(Expression {
        ty: value.ty.clone(),
        kind,
        span: value.span,
    })
}

fn scalar_binary(
    scalar: Scalar,
    operation: Binary,
    left: Expression,
    right: Expression,
    span: Span,
) -> Expression {
    Expression {
        ty: Type::Scalar(scalar),
        kind: ExpressionKind::CheckedBinary {
            operation,
            left: Box::new(left),
            right: Box::new(right),
        },
        span,
    }
}
