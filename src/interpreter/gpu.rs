//! Offload checked pointwise loops through a transactional value snapshot.
//! GPU failure runs the unchanged interpreter loop, without publishing any
//! device results or introducing a shared-write grant.
use super::*;
use crate::gpu::auto::{Bound, Input, InputKind, Plan, Update};
use crate::ir::Function;

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Declined,
    Failed,
    Committed { fuel: u64 },
}

fn ordinary_index(local: &Option<Value>) -> Option<usize> {
    let Some(Value::Cell(cell, false)) = local else {
        return None;
    };
    let Value::Integer(value) = *cell.borrow() else {
        return None;
    };
    usize::try_from(value).ok()
}

fn bound_value(bound: Bound, locals: &[Option<Value>]) -> Option<usize> {
    match bound {
        Bound::Literal(value) => Some(value),
        Bound::Scalar(slot) => {
            let Some(Value::Cell(value, _)) = locals.get(slot)? else {
                return None;
            };
            let Value::Integer(value) = *value.borrow() else {
                return None;
            };
            usize::try_from(value).ok()
        }
        Bound::ArrayLength(slot) => {
            let Some(Value::CellMap(map, _)) = locals.get(slot)? else {
                return None;
            };
            Some(map.borrow().len())
        }
    }
}

fn append_value(bytes: &mut Vec<u8>, value: &Value, scalar: Scalar) -> Option<()> {
    match (value, scalar) {
        (Value::F32(value), Scalar::Float(32)) if value.is_finite() => {
            bytes.extend_from_slice(&value.to_le_bytes())
        }
        (Value::F64(value), Scalar::Float(64)) if value.is_finite() => {
            bytes.extend_from_slice(&value.to_le_bytes())
        }
        _ => return None,
    }
    Some(())
}

fn snapshot(input: Input, start: usize, end: usize, locals: &[Option<Value>]) -> Option<Vec<u8>> {
    let width = (input.scalar.bits() / 8) as usize;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact((end - start).checked_mul(width)?)
        .ok()?;
    match input.kind {
        InputKind::Element => {
            let Some(Value::CellMap(map, _)) = locals.get(input.slot)? else {
                return None;
            };
            let storage = map.borrow();
            for value in storage.get(start..end)? {
                let Value::Cell(cell, _) = value else {
                    return None;
                };
                append_value(&mut bytes, &cell.borrow(), input.scalar)?;
            }
        }
        InputKind::Broadcast => {
            let Some(Value::Cell(cell, _)) = locals.get(input.slot)? else {
                return None;
            };
            let value = cell.borrow();
            for _ in start..end {
                append_value(&mut bytes, &value, input.scalar)?;
            }
        }
    }
    Some(bytes)
}

fn decode(bytes: &[u8], scalar: Scalar) -> Option<Vec<Value>> {
    let width = (scalar.bits() / 8) as usize;
    if !bytes.len().is_multiple_of(width) {
        return None;
    }
    let mut values = Vec::new();
    values.try_reserve_exact(bytes.len() / width).ok()?;
    for item in bytes.chunks_exact(width) {
        let value = match scalar {
            Scalar::Float(32) => {
                let value = f32::from_le_bytes(item.try_into().ok()?);
                if !value.is_finite() {
                    return None;
                }
                Value::F32(value)
            }
            Scalar::Float(64) => {
                let value = f64::from_le_bytes(item.try_into().ok()?);
                if !value.is_finite() {
                    return None;
                }
                Value::F64(value)
            }
            _ => return None,
        };
        values.push(value);
    }
    Some(values)
}

fn commit(plan: &Plan, start: usize, end: usize, output: Vec<Value>, locals: &mut [Option<Value>]) {
    let Some(Value::CellMap(mut destination, false)) = locals[plan.output].take() else {
        unreachable!("guarded ordinary GPU output")
    };
    for (offset, value) in output.into_iter().enumerate() {
        let saved = destination.borrow().clone();
        let path = [(start + offset, saved)];
        match plan.update {
            Update::Fresh => {
                *mutable_leaf(&mut destination, path) =
                    Value::Cell(Rc::new(RefCell::new(value)), false)
            }
            Update::Ordinary => detach_path(&mut destination, path, value),
        }
    }
    locals[plan.output] = Some(Value::CellMap(destination, false));
    let Some(Value::Cell(cell, false)) = locals[plan.index].take() else {
        unreachable!("guarded ordinary GPU induction")
    };
    let value = Value::Integer(end as i128);
    let cell = if Rc::strong_count(&cell) == 1 {
        *cell.borrow_mut() = value;
        cell
    } else {
        Rc::new(RefCell::new(value))
    };
    locals[plan.index] = Some(Value::Cell(cell, false));
}

fn attempt(
    plan: &Plan,
    locals: &mut [Option<Value>],
    fuel: u64,
    dispatch: impl FnOnce(&Function, &[Vec<u8>], usize, &mut [u8]) -> Result<(), String>,
) -> Outcome {
    let Some(start) = locals.get(plan.index).and_then(ordinary_index) else {
        return Outcome::Declined;
    };
    let Some(end) = bound_value(plan.bound, locals) else {
        return Outcome::Declined;
    };
    let Some(count) = end.checked_sub(start) else {
        return Outcome::Declined;
    };
    if !plan.worth_launching(count) {
        return Outcome::Declined;
    }
    let Some(cost) = plan.fuel(count).filter(|cost| *cost <= fuel) else {
        return Outcome::Declined;
    };
    // All bounds are checked before staging. Any runtime write grant causes
    // replay: ordinary CoW is crucial to removing cross-iteration aliases.
    let Some(Value::CellMap(map, false)) = locals.get(plan.output).and_then(Option::as_ref) else {
        return Outcome::Declined;
    };
    if end > map.borrow().len() {
        return Outcome::Declined;
    }
    let Some(inputs) = plan
        .inputs
        .iter()
        .map(|&input| snapshot(input, start, end, locals))
        .collect::<Option<Vec<_>>>()
    else {
        return Outcome::Declined;
    };
    let Some(size) = count.checked_mul((plan.scalar.bits() / 8) as usize) else {
        return Outcome::Declined;
    };
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(size).is_err() {
        return Outcome::Declined;
    }
    bytes.resize(size, 0);
    if dispatch(&plan.worker, &inputs, count, &mut bytes).is_err() {
        return Outcome::Failed;
    }
    // CPU/device NaN payload propagation need not agree. Do not publish
    // nonfinite values from the automatic path, even after a successful launch.
    let Some(output) = decode(&bytes, plan.scalar) else {
        return Outcome::Declined;
    };
    commit(plan, start, end, output, locals);
    Outcome::Committed { fuel: cost }
}

impl Interpreter<'_, '_> {
    pub(super) fn try_gpu_while(
        &mut self,
        condition: &Expression,
        body: &Block,
        locals: &mut [Option<Value>],
    ) -> bool {
        let Some(gpu) = self.auto_gpu else {
            return false;
        };
        if self.gpu_failed
            || self.observations.is_some()
            || self.worker_fuel.is_some()
            || !self.stack.has_margin(4 * 1024 * 1024)
        {
            return false;
        }
        let Some(plan) = Plan::derive(condition, body).filter(|plan| plan.verify(condition, body))
        else {
            return false;
        };
        match attempt(&plan, locals, self.fuel, |worker, inputs, count, result| {
            gpu.execute(worker, inputs, count, result)
        }) {
            Outcome::Committed { fuel } => {
                self.fuel -= fuel;
                self.last_span = plan.final_span;
                true
            }
            Outcome::Failed => {
                self.gpu_failed = true;
                false
            }
            Outcome::Declined => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COUNT: usize = 1 << 16;

    fn pointwise() -> (Program, Expression, Block, Plan) {
        let source = "$a = [2.0; 65536]; $b = [3.0; 65536]; $out = [0.0; 65536]; $i: usize = 0; * i < a.len() { out[i] = a[i] * b[i] + 1.0; i += 1; } print(out[0]);";
        let program = crate::redesign::check(source).unwrap();
        let (condition, body) = program.functions[program.entry]
            .body
            .statements
            .iter()
            .find_map(|statement| match statement {
                Statement::While {
                    condition, body, ..
                } => Some((condition.clone(), body.clone())),
                _ => None,
            })
            .unwrap();
        let plan = Plan::derive(&condition, &body).unwrap();
        (program, condition, body, plan)
    }

    fn repeated(value: f32, length: usize) -> Value {
        let cell = Value::Cell(Rc::new(RefCell::new(Value::F32(value))), false);
        Value::CellMap(cell_map(CellMapStorage::Entries(vec![cell; length])), false)
    }

    fn locals(plan: &Plan, count: usize) -> Vec<Option<Value>> {
        let mut locals = vec![None; 4];
        locals[plan.inputs[0].slot] = Some(repeated(2.0, count));
        locals[plan.inputs[1].slot] = Some(repeated(3.0, count));
        locals[plan.output] = Some(repeated(0.0, count));
        locals[plan.index] = Some(Value::Cell(Rc::new(RefCell::new(Value::Integer(0))), false));
        locals
    }

    fn first(map: &Value) -> Value {
        let Value::CellMap(map, _) = map else {
            panic!("array")
        };
        let Value::Cell(cell, _) = &map.borrow()[0] else {
            panic!("cell")
        };
        cell.borrow().clone()
    }

    #[test]
    fn verifies_checked_plan_and_preserves_ordinary_aliases() {
        let (_, condition, body, plan) = pointwise();
        assert!(plan.verify(&condition, &body));
        let mut forged = plan.clone();
        forged.output = plan.inputs[0].slot;
        assert!(!forged.verify(&condition, &body));
        assert!(
            !Plan::derive(
                &condition,
                &Block {
                    statements: vec![Statement::Break],
                    locals: vec![],
                    returns: false
                }
            )
            .is_some()
        );
        let mut values = locals(&plan, COUNT);
        let old_output = values[plan.output].as_ref().unwrap().clone();
        let old_index = values[plan.index].as_ref().unwrap().clone();
        let result = attempt(&plan, &mut values, u64::MAX, |_, input, count, output| {
            assert_eq!(count, COUNT);
            assert_eq!(input[0][..4], 2.0_f32.to_le_bytes());
            assert_eq!(input[1][..4], 3.0_f32.to_le_bytes());
            for chunk in output.as_chunks_mut::<4>().0 {
                chunk.copy_from_slice(&7.0_f32.to_le_bytes());
            }
            Ok(())
        });
        assert_eq!(
            result,
            Outcome::Committed {
                fuel: plan.fuel(COUNT).unwrap()
            }
        );
        assert_eq!(first(&old_output), Value::F32(0.0));
        assert_eq!(
            first(values[plan.output].as_ref().unwrap()),
            Value::F32(7.0)
        );
        assert_eq!(ordinary_index(&Some(old_index)), Some(0));
        assert_eq!(ordinary_index(&values[plan.index]), Some(COUNT));
    }

    #[test]
    fn certificate_rejects_shared_effectful_and_indirect_loops() {
        let (_, condition, body, _) = pointwise();
        let mut shared = body.clone();
        let Statement::CellPathRebind { shared: grant, .. } = &mut shared.statements[0] else {
            unreachable!()
        };
        *grant = true;
        assert!(Plan::derive(&condition, &shared).is_none());
        let mut indirect = body.clone();
        let Statement::CellPathRebind { path, .. } = &mut indirect.statements[0] else {
            unreachable!()
        };
        let [CellProjection::Index(index)] = path.as_mut_slice() else {
            unreachable!()
        };
        index.kind = ExpressionKind::Integer(0);
        assert!(Plan::derive(&condition, &indirect).is_none());
        let mut effectful = body;
        effectful.statements.insert(
            0,
            Statement::Print {
                value: condition.clone(),
                newline: true,
            },
        );
        assert!(Plan::derive(&condition, &effectful).is_none());
    }

    #[test]
    fn driver_failure_and_unsafe_runtime_inputs_leave_bindings_unmodified() {
        let (_, _, _, plan) = pointwise();
        let mut values = locals(&plan, COUNT);
        let old = values.clone();
        assert_eq!(
            attempt(&plan, &mut values, u64::MAX, |_, _, _, output| {
                output.fill(42);
                Err("driver failure".into())
            }),
            Outcome::Failed
        );
        assert_eq!(values, old);
        assert_eq!(
            attempt(&plan, &mut values, 1, |_, _, _, _| panic!("fuel guard")),
            Outcome::Declined
        );
        values[plan.inputs[1].slot] = Some(repeated(3.0, 1));
        assert_eq!(
            attempt(&plan, &mut values, u64::MAX, |_, _, _, _| panic!(
                "bounds guard"
            )),
            Outcome::Declined
        );
        values = locals(&plan, COUNT);
        let Some(Value::CellMap(_, grant)) = &mut values[plan.output] else {
            unreachable!()
        };
        *grant = true;
        assert_eq!(
            attempt(&plan, &mut values, u64::MAX, |_, _, _, _| panic!(
                "shared-write guard"
            )),
            Outcome::Declined
        );
        values = locals(&plan, COUNT);
        assert_eq!(
            attempt(&plan, &mut values, u64::MAX, |_, _, _, output| {
                output[..4].copy_from_slice(&f32::NAN.to_le_bytes());
                Ok(())
            }),
            Outcome::Declined
        );
        assert_eq!(
            first(values[plan.output].as_ref().unwrap()),
            Value::F32(0.0)
        );
    }

    #[test]
    fn fuel_certificate_matches_checked_interpreter() {
        let (program, condition, body, plan) = pointwise();
        let count = 17;
        let mut values = locals(&plan, count);
        let span = condition.span;
        let block = Block {
            statements: vec![Statement::While {
                condition,
                body,
                span,
            }],
            locals: vec![],
            returns: false,
        };
        let initial_fuel = 1_000;
        let mut interpreter = Interpreter {
            program: &program,
            fuel: initial_fuel,
            worker_fuel: None,
            input: &mut io::empty(),
            output: &mut |_| {},
            observations: None,
            c_library: None,
            cli_host: None,
            auto_gpu: None,
            gpu_failed: false,
            current: program.entry,
            stack: StackBudget::current(),
            last_span: span,
        };
        assert!(interpreter.block(&block, &mut values).is_ok());
        assert_eq!(initial_fuel - interpreter.fuel, plan.fuel(count).unwrap());
        assert_eq!(interpreter.last_span, plan.final_span);
    }
}
