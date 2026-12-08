// Discover a return type when a call closes a cycle before the ordinary checker
// has finished the callee. Probe IR is discarded. The full body is still checked.
use super::*;

pub(super) struct Probe {
    path: Vec<usize>,
    allow_defaults: bool,
    remaining: usize,
}

impl Compiler<'_> {
    pub(super) fn infer_result(&mut self, index: usize, allow_defaults: bool) -> Option<Type> {
        let instance = &self.instances[index];
        let (function, parameters, generics) = (
            instance.declaration,
            instance.parameters.clone(),
            instance.generics.clone(),
        );
        self.infer_signature(function, &parameters, &generics, allow_defaults)
    }

    pub(super) fn infer_signature(
        &mut self,
        function: usize,
        parameters: &[Type],
        generics: &HashMap<String, Type>,
        allow_defaults: bool,
    ) -> Option<Type> {
        self.return_probe = Some(Probe {
            path: Vec::new(),
            allow_defaults,
            remaining: 4096,
        });
        let result = self.probe_signature(function, parameters, generics);
        self.return_probe = None;
        result
    }

    pub(super) fn probe_signature(
        &mut self,
        index: usize,
        parameters: &[Type],
        generics: &HashMap<String, Type>,
    ) -> Option<Type> {
        let function = &self.functions[index];
        if let Some(ty) = &function.return_type {
            return self.binding_annotation(ty, generics, origin()).ok();
        }
        if let Some(ty) = self
            .instances
            .iter()
            .find(|instance| {
                !instance.synthetic
                    && instance.declaration == index
                    && instance.parameters == parameters
                    && &instance.generics == generics
            })
            .and_then(|instance| instance.result.as_ref())
        {
            return Some(source_type(ty));
        }
        let probe = self.return_probe.as_mut()?;
        if probe.path.contains(&index) || probe.path.len() >= MAX_CALL_DEPTH {
            return None;
        }
        probe.remaining = probe.remaining.checked_sub(1)?;
        probe.path.push(index);
        let mut checker = Checker::new(self, index, None, false, generics.clone());
        let result = checker
            .probe_parameters(&function.params, parameters)
            .or_else(|| checker.probe_block(&function.body, ProbeGoal::Function));
        self.return_probe.as_mut()?.path.pop();
        result
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ProbeGoal {
    Function,
    ExplicitReturn,
    Yield,
}

// Immediate expression operands. Blocks and match arms have lexical bindings
// and are visited separately. A closure's returns belong to its own function.
pub(super) fn find_operand<T>(
    value: &Expr,
    mut visit: impl FnMut(&Expr) -> Option<T>,
) -> Option<T> {
    match &value.kind {
        ExprKind::Array(values) => values.iter().find_map(visit),
        ExprKind::ArrayRepeat { value, count } => visit(count).or_else(|| visit(value)),
        ExprKind::Record { fields, .. } => fields.iter().find_map(|(_, value)| visit(value)),
        ExprKind::Call { callee, args } => visit(callee).or_else(|| args.iter().find_map(visit)),
        ExprKind::Binary { left, right, .. } => visit(left).or_else(|| visit(right)),
        ExprKind::Index { base, index } => visit(base).or_else(|| visit(index)),
        ExprKind::Slice {
            base, start, end, ..
        } => visit(base).or_else(|| visit(start)).or_else(|| visit(end)),
        ExprKind::Field { receiver, .. } => receiver.as_deref().and_then(visit),
        ExprKind::Share(value)
        | ExprKind::Unary { value, .. }
        | ExprKind::If {
            condition: value, ..
        } => visit(value),
        ExprKind::Match { subjects, .. } => subjects.iter().find_map(visit),
        ExprKind::Lambda { .. } | ExprKind::Block(_) | ExprKind::Literal(_) | ExprKind::Name(_) => {
            None
        }
    }
}

pub(super) fn loop_inputs(header: &LoopHeader) -> impl Iterator<Item = &Expr> {
    let operands = match header {
        LoopHeader::While(value) => [Some(value), None],
        LoopHeader::Each {
            iterable,
            range_end,
            ..
        } => [Some(iterable), range_end.as_ref().map(|(end, _)| end)],
        LoopHeader::Always => [None, None],
    };
    operands.into_iter().flatten()
}

pub(super) fn has_explicit_return(block: &ast::Block) -> bool {
    block.statements.iter().any(|stmt| match stmt {
        Stmt::Return(_) => true,
        Stmt::If { branches, fallback } => {
            branches
                .iter()
                .any(|(c, b)| contains_return(c) || has_explicit_return(b))
                || fallback.as_ref().is_some_and(has_explicit_return)
        }
        Stmt::Loop { header, body } => {
            loop_inputs(header).any(contains_return) || has_explicit_return(body)
        }
        Stmt::Expr(value) | Stmt::Bind { value, .. } => contains_return(value),
        Stmt::Assign { target, value, .. } => contains_return(target) || contains_return(value),
        _ => false,
    }) || block.tail.as_deref().is_some_and(contains_return)
}

pub(super) fn contains_return(value: &Expr) -> bool {
    find_operand(value, |e| contains_return(e).then_some(())).is_some()
        || match &value.kind {
            ExprKind::Block(block) => has_explicit_return(block),
            ExprKind::If { yes, no, .. } => has_explicit_return(yes) || has_explicit_return(no),
            ExprKind::Match { cases, .. } => cases.iter().any(|case| contains_return(&case.body)),
            _ => false,
        }
}

impl Checker<'_, '_> {
    fn probe_bind(&mut self, name: &str, ty: Type) {
        let _ = self.declare(name, return_abi(ty, false), origin());
    }

    fn probe_parameters(&mut self, params: &[ast::Param], arguments: &[Type]) -> Option<Type> {
        let expanded = variadics::parameters(params, arguments.len())?;
        let mut count = 0;
        for (param, actual) in expanded.zip(arguments) {
            let Some(variadic) = &param.variadic else {
                self.probe_bind(&param.name, actual.clone());
                continue;
            };
            count += 1;
            if let Some(arms) = &variadic.mapping {
                let arm = self.select_mapping(arms, actual, origin()).ok()?;
                self.scopes.push(HashMap::new());
                if let Some((binding, _)) = &arm.binding {
                    self.probe_bind(binding, actual.clone());
                }
                let result = self.probe_effect(&arm.body);
                self.scopes.pop();
                if result.is_some() {
                    return result;
                }
            }
        }
        if let Some(param) = params.iter().find(|param| param.variadic.is_some()) {
            let element = self
                .compiler
                .binding_annotation(param.ty.as_ref()?, &self.generics, origin())
                .ok()?;
            let ty = array_type(element, Some(count), origin()).ok()?;
            self.probe_bind(&param.name, ty);
        }
        None
    }

    // An unsuccessful candidate may leave scopes or temporaries in its checker.
    // Give each attempt its own locals, while sharing declaration lookup.
    fn probe_leaf(&mut self, value: &Expr) -> Option<Type> {
        let mut checker = Checker::new(
            self.compiler,
            self.declaration,
            None,
            false,
            self.generics.clone(),
        );
        checker.scopes.clone_from(&self.scopes);
        checker.locals.clone_from(&self.locals);
        // A returning operand has no fallthrough value from which to infer a type.
        checker
            .expr(value, None)
            .ok()
            .filter(|e| !expression_terminates(e))
            .map(|e| source_type(&e.ty))
    }

    fn probe_block(&mut self, block: &ast::Block, goal: ProbeGoal) -> Option<Type> {
        self.scopes.push(HashMap::new());
        let mut result = None;
        for stmt in &block.statements {
            if goal != ProbeGoal::Yield {
                result = self.probe_statement_return(stmt);
                if result.is_some() {
                    break;
                }
            }
            if let Stmt::Bind {
                name, ty, value, ..
            } = stmt
            {
                let ty = ty
                    .as_ref()
                    .and_then(|ty| {
                        self.compiler
                            .binding_annotation(ty, &self.generics, origin())
                            .ok()
                    })
                    .or_else(|| self.probe_value(value));
                if let Some(ty) = ty {
                    self.probe_bind(name, ty);
                }
            }
        }
        if result.is_none() {
            if let Some(tail) = &block.tail {
                if goal != ProbeGoal::Yield {
                    result = self.probe_effect(tail);
                }
                if goal != ProbeGoal::ExplicitReturn && result.is_none() {
                    result = self.probe_value(tail);
                }
            } else if goal != ProbeGoal::ExplicitReturn && !has_explicit_return(block) {
                result = Some(Type::Unit);
            }
        }
        self.scopes.pop();
        result
    }

    fn probe_statement_return(&mut self, stmt: &Stmt) -> Option<Type> {
        match stmt {
            Stmt::Return(Some(value)) => {
                self.probe_effect(value).or_else(|| self.probe_value(value))
            }
            Stmt::Return(None) => Some(Type::Unit),
            Stmt::Bind { value, .. } | Stmt::Expr(value) => self.probe_effect(value),
            Stmt::Assign { target, value, .. } => self
                .probe_effect(target)
                .or_else(|| self.probe_effect(value)),
            Stmt::If { branches, fallback } => branches
                .iter()
                .find_map(|(c, b)| {
                    self.probe_effect(c)
                        .or_else(|| self.probe_block(b, ProbeGoal::ExplicitReturn))
                })
                .or_else(|| {
                    fallback
                        .as_ref()
                        .and_then(|b| self.probe_block(b, ProbeGoal::ExplicitReturn))
                }),
            Stmt::Loop { header, body } => {
                if let Some(ty) = loop_inputs(header).find_map(|e| self.probe_effect(e)) {
                    return Some(ty);
                }
                self.scopes.push(HashMap::new());
                if let LoopHeader::Each {
                    name,
                    iterable,
                    range_end,
                    ..
                } = header
                    && let Some(ty) = self.probe_leaf(match range_end {
                        Some((end, _)) if unconstrained(iterable) && !unconstrained(end) => end,
                        _ => iterable,
                    })
                {
                    match ty {
                        Type::Scalar(scalar) if range_end.is_some() && scalar.integer() => {
                            self.probe_bind(name, Type::Scalar(scalar))
                        }
                        Type::CellArray(element, _) => self.probe_bind(name, source_type(&element)),
                        Type::Scalar(Scalar::Str) => {
                            self.probe_bind(name, Type::Scalar(Scalar::Char))
                        }
                        _ => {}
                    }
                }
                let ty = self.probe_block(body, ProbeGoal::ExplicitReturn);
                self.scopes.pop();
                ty
            }
            Stmt::Break | Stmt::Continue => None,
        }
    }

    fn probe_effect(&mut self, value: &Expr) -> Option<Type> {
        find_operand(value, |e| self.probe_effect(e)).or_else(|| match &value.kind {
            ExprKind::Block(block) => self.probe_block(block, ProbeGoal::ExplicitReturn),
            ExprKind::If { yes, no, .. } => self
                .probe_block(yes, ProbeGoal::ExplicitReturn)
                .or_else(|| self.probe_block(no, ProbeGoal::ExplicitReturn)),
            ExprKind::Match { subjects, cases }
                if cases.iter().any(|case| contains_return(&case.body)) =>
            {
                self.probe_cases(subjects, cases, false)
            }
            _ => None,
        })
    }

    fn probe_cases(
        &mut self,
        subjects: &[Expr],
        cases: &[ast::Case],
        needs_value: bool,
    ) -> Option<Type> {
        let sources = subjects
            .iter()
            .map(|subject| self.probe_leaf(subject))
            .collect::<Option<Vec<_>>>()?;
        cases.iter().find_map(|case| {
            self.scopes.push(HashMap::new());
            for (column, source) in case.patterns.iter().zip(&sources) {
                self.probe_pattern(&column[0], source);
            }
            let ty = if needs_value {
                self.probe_value(&case.body)
            } else {
                self.probe_effect(&case.body)
            };
            self.scopes.pop();
            ty
        })
    }

    fn probe_value(&mut self, value: &Expr) -> Option<Type> {
        let probe = self.compiler.return_probe.as_mut()?;
        probe.remaining = probe.remaining.checked_sub(1)?;
        if !probe.allow_defaults && unconstrained(value) {
            return None;
        }
        match &value.kind {
            ExprKind::If { yes, no, .. } => self
                .probe_block(yes, ProbeGoal::Yield)
                .or_else(|| self.probe_block(no, ProbeGoal::Yield)),
            ExprKind::Block(block) => self.probe_block(block, ProbeGoal::Yield),
            ExprKind::Match { subjects, cases } => self.probe_cases(subjects, cases, true),
            ExprKind::Binary { op, left, right } if binary_op(*op).arithmetic() => {
                self.probe_value(left).or_else(|| self.probe_value(right))
            }
            ExprKind::Binary { .. }
            | ExprKind::Unary {
                op: UnaryOp::Not, ..
            } => Some(Type::Scalar(Scalar::Bool)),
            ExprKind::Unary {
                op: UnaryOp::Neg,
                value,
            } => self.probe_value(value),
            _ => self.probe_leaf(value),
        }
    }
}
