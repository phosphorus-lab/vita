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
        self.return_probe = Some(Probe {
            path: Vec::new(),
            allow_defaults,
            remaining: 4096,
        });
        let result = self.probe_signature(function, &parameters, &generics);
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
            return self.annotation(ty, generics, origin()).ok();
        }
        if let Some(ty) = self
            .instances
            .iter()
            .find(|instance| {
                instance.declaration == index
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
        let mut checker = Checker::new(self, None, false, generics.clone());
        checker.module = crate::redesign_prepare::module_of(&function.name);
        for (param, ty) in function.params.iter().zip(parameters) {
            checker.probe_bind(&param.name, ty.clone());
        }
        let result = checker.probe_block(&function.body, true);
        self.return_probe.as_mut()?.path.pop();
        result
    }
}

pub(super) fn has_value_return(block: &ast::Block) -> bool {
    block.statements.iter().any(|stmt| match stmt {
        Stmt::Return(Some(_)) => true,
        Stmt::If { branches, fallback } => {
            branches.iter().any(|(_, b)| has_value_return(b))
                || fallback.as_ref().is_some_and(has_value_return)
        }
        Stmt::Loop { body, .. } => has_value_return(body),
        Stmt::Expr(value) => effect_returns_value(value),
        _ => false,
    })
}

fn effect_returns_value(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Block(block) => has_value_return(block),
        ExprKind::Match { cases, .. } => cases.iter().any(|case| effect_returns_value(&case.body)),
        _ => false,
    }
}

impl Checker<'_, '_> {
    fn probe_bind(&mut self, name: &str, ty: Type) {
        let _ = self.declare(name, return_abi(ty, false), origin());
    }

    // An unsuccessful candidate may leave scopes or temporaries in its checker.
    // Give each attempt its own locals, while sharing declaration lookup.
    fn probe_leaf(&mut self, value: &Expr) -> Option<Type> {
        let mut checker = Checker::new(self.compiler, None, false, self.generics.clone());
        checker.module = self.module;
        checker.scopes.clone_from(&self.scopes);
        checker.locals.clone_from(&self.locals);
        checker.expr(value, None).ok().map(|e| source_type(&e.ty))
    }

    fn probe_block(&mut self, block: &ast::Block, use_tail: bool) -> Option<Type> {
        self.scopes.push(HashMap::new());
        let mut result = None;
        for stmt in &block.statements {
            result = match stmt {
                Stmt::Return(Some(value)) => self.probe_value(value),
                Stmt::Return(None) => Some(Type::Unit),
                Stmt::Bind {
                    name, ty, value, ..
                } => {
                    let ty = ty
                        .as_ref()
                        .and_then(|ty| self.compiler.annotation(ty, &self.generics, origin()).ok())
                        .or_else(|| self.probe_value(value));
                    if let Some(ty) = ty {
                        self.probe_bind(name, ty);
                    }
                    None
                }
                Stmt::If { branches, fallback } => branches
                    .iter()
                    .find_map(|(_, b)| self.probe_block(b, false))
                    .or_else(|| fallback.as_ref().and_then(|b| self.probe_block(b, false))),
                Stmt::Loop { header, body } => {
                    self.scopes.push(HashMap::new());
                    if let LoopHeader::Each { name, iterable, .. } = header
                        && let Some(Type::CellArray(element, _)) = self.probe_leaf(iterable)
                    {
                        self.probe_bind(name, source_type(&element));
                    }
                    let ty = self.probe_block(body, false);
                    self.scopes.pop();
                    ty
                }
                Stmt::Expr(value) => self.probe_effect(value),
                _ => None,
            };
            if result.is_some() {
                break;
            }
        }
        if result.is_none() && use_tail {
            result = match &block.tail {
                Some(value) => self.probe_value(value),
                None if !has_value_return(block) => Some(Type::Unit),
                None => None,
            };
        }
        self.scopes.pop();
        result
    }

    fn probe_effect(&mut self, value: &Expr) -> Option<Type> {
        match &value.kind {
            ExprKind::Block(block) => self.probe_block(block, false),
            ExprKind::Match { value, cases } => self.probe_cases(value, cases, false),
            _ => None,
        }
    }

    fn probe_cases(
        &mut self,
        scrutinee: &Expr,
        cases: &[ast::Case],
        needs_value: bool,
    ) -> Option<Type> {
        let source = self.probe_leaf(scrutinee)?;
        cases.iter().find_map(|case| {
            self.scopes.push(HashMap::new());
            self.probe_pattern(&case.pattern, &source);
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
                .probe_block(yes, true)
                .or_else(|| self.probe_block(no, true)),
            ExprKind::Block(block) => self.probe_block(block, true),
            ExprKind::Match { value, cases } => self.probe_cases(value, cases, true),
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
