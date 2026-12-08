use super::visit::{self, Visit};
use super::*;
use std::collections::{BTreeMap, BTreeSet};

/// Give each lexical lambda a receiver type and an invoke method. Its fields
/// hold the references visible when that particular closure value was created.
#[derive(Default)]
struct Lift {
    locals: BTreeSet<String>,
    items: Vec<Item>,
    next_by_module: BTreeMap<Option<usize>, usize>,
    module: Option<usize>,
    in_impl: bool,
}

fn var(name: &str, span: vita_parser::ast::Span) -> Expr {
    Expr {
        kind: ExprKind::Name(vec![name.to_owned()]),
        span,
    }
}

impl Visit for Lift {
    fn binding(&mut self, name: &mut String) {
        self.locals.insert(name.clone());
    }
    fn function(&mut self, f: &mut Function) -> Result<(), Diagnostic> {
        let saved = std::mem::replace(
            &mut self.locals,
            f.params.iter().map(|p| p.name.clone()).collect(),
        );
        if self.in_impl {
            self.locals.insert("#receiver".into());
        }
        let result = visit::walk_function(self, f);
        self.locals = saved;
        result
    }
    fn mapping_arm(&mut self, arm: &mut vita_parser::ast::MappingArm) -> Result<(), Diagnostic> {
        let outer = self.locals.clone();
        if let Some((name, _)) = &arm.binding {
            self.locals.insert(name.clone());
        }
        let result = self.expr(&mut arm.body);
        self.locals = outer;
        result
    }
    fn block(&mut self, block: &mut Block) -> Result<(), Diagnostic> {
        let outer = self.locals.clone();
        for s in &mut block.statements {
            if let Stmt::Loop {
                header:
                    LoopHeader::Each {
                        name,
                        iterable,
                        range_end,
                        ..
                    },
                body,
            } = s
            {
                self.expr(iterable)?;
                if let Some((end, _)) = range_end {
                    self.expr(end)?;
                }
                let scope = self.locals.clone();
                self.locals.insert(name.clone());
                self.block(body)?;
                self.locals = scope;
            } else {
                visit::walk_stmt(self, s)?;
            }
        }
        if let Some(e) = &mut block.tail {
            self.expr(e)?;
        }
        self.locals = outer;
        Ok(())
    }
    fn expr(&mut self, e: &mut Expr) -> Result<(), Diagnostic> {
        match &mut e.kind {
            ExprKind::Lambda { params, body } => {
                let scope = self.locals.clone();
                self.locals.extend(params.iter().map(|p| p.name.clone()));
                // First turn inner lambdas into constructors. Any free values they
                // need will then be ordinary capture expressions of the outer one.
                if self.in_impl {
                    ExplicitReceiver.expr(body)?;
                }
                self.expr(body)?;
                self.locals = scope;
                let next = self.next_by_module.entry(self.module).or_default();
                let id = *next;
                *next += 1;
                let suffix = self.module.map(|m| format!("#m{m}.")).unwrap_or_default();
                let id = format!("{id}{suffix}");
                let name = format!("#closure{id}");
                let mut rewrite = Capture {
                    outer: &self.locals,
                    local: params.iter().map(|p| p.name.clone()).collect(),
                    fields: BTreeSet::new(),
                };
                for ty in params.iter_mut().filter_map(|param| param.ty.as_mut()) {
                    rewrite.ty(ty)?;
                }
                rewrite.expr(body)?;
                let fields = rewrite
                    .fields
                    .into_iter()
                    .map(|field| {
                        let value = var(&field, e.span);
                        (field, value)
                    })
                    .collect();
                let target = Type::Named {
                    path: vec![name.clone()],
                    args: vec![],
                };
                self.items.push(Item::Struct {
                    public: false,
                    name,
                    generics: vec![],
                    fields: vec![],
                });
                self.items.push(Item::Impl {
                    capability: None,
                    target,
                    generics: vec![],
                    methods: vec![Function {
                        source: None,
                        bounds: vec![],
                        name: "invoke".into(),
                        public: false,
                        generics: vec![],
                        params: params.clone(),
                        return_type: None,
                        body: Block {
                            statements: vec![],
                            tail: Some(body.clone()),
                        },
                    }],
                });
                e.kind = ExprKind::Call {
                    callee: Box::new(var(&format!("#environment{id}"), e.span)),
                    args: vec![Expr {
                        kind: ExprKind::Record { ty: None, fields },
                        span: e.span,
                    }],
                };
                Ok(())
            }
            ExprKind::Match { subjects, cases } => {
                for subject in subjects {
                    self.expr(subject)?;
                }
                for case in cases {
                    let outer = self.locals.clone();
                    for column in &case.patterns {
                        if let Pattern::Variant { bindings, .. } = &column[0] {
                            self.locals.extend(
                                bindings
                                    .iter()
                                    .filter(|(name, _)| name != "_")
                                    .map(|(name, _)| name.clone()),
                            );
                        }
                    }
                    self.expr(&mut case.body)?;
                    self.locals = outer;
                }
                Ok(())
            }
            _ => visit::walk_expr(self, e),
        }
    }
}

struct Capture<'a> {
    outer: &'a BTreeSet<String>,
    local: BTreeSet<String>,
    fields: BTreeSet<String>,
}
impl Visit for Capture<'_> {
    fn binding(&mut self, n: &mut String) {
        self.local.insert(n.clone());
    }
    fn block(&mut self, b: &mut Block) -> Result<(), Diagnostic> {
        let outer = self.local.clone();
        for s in &mut b.statements {
            if let Stmt::Loop {
                header:
                    LoopHeader::Each {
                        name,
                        iterable,
                        range_end,
                        ..
                    },
                body,
            } = s
            {
                self.expr(iterable)?;
                if let Some((end, _)) = range_end {
                    self.expr(end)?;
                }
                let scope = self.local.clone();
                self.local.insert(name.clone());
                self.block(body)?;
                self.local = scope;
            } else {
                visit::walk_stmt(self, s)?;
            }
        }
        if let Some(e) = &mut b.tail {
            self.expr(e)?;
        }
        self.local = outer;
        Ok(())
    }
    fn expr(&mut self, e: &mut Expr) -> Result<(), Diagnostic> {
        match &mut e.kind {
            ExprKind::Name(path)
                if path.len() == 1
                    && !self.local.contains(&path[0])
                    && self.outer.contains(&path[0]) =>
            {
                let name = path[0].clone();
                self.fields.insert(name.clone());
                e.kind = ExprKind::Field {
                    receiver: None,
                    name,
                };
            }
            ExprKind::Match { subjects, cases } => {
                for subject in subjects {
                    self.expr(subject)?;
                }
                for case in cases {
                    let scope = self.local.clone();
                    for column in &case.patterns {
                        if let Pattern::Variant { bindings, .. } = &column[0] {
                            self.local.extend(
                                bindings
                                    .iter()
                                    .filter(|(name, _)| name != "_")
                                    .map(|(name, _)| name.clone()),
                            );
                        }
                    }
                    self.expr(&mut case.body)?;
                    self.local = scope;
                }
            }
            _ => visit::walk_expr(self, e)?,
        }
        Ok(())
    }
}

pub(super) fn lower(p: &mut Program) -> Result<(), Diagnostic> {
    let mut lift = Lift::default();
    for item in &mut p.items {
        match item {
            Item::Function(f) => {
                lift.in_impl = false;
                lift.module = super::module_of(&f.name);
                lift.function(f)?;
            }
            Item::Class { name, methods, .. } => {
                lift.in_impl = true;
                lift.module = super::module_of(name);
                for f in methods {
                    lift.function(f)?;
                }
            }
            Item::Impl {
                target: Type::Named { path, .. },
                methods,
                ..
            } => {
                lift.in_impl = true;
                let target_module = path.first().and_then(|p| super::module_of(p));
                for f in methods {
                    lift.module = target_module.or_else(|| super::module_of(&f.name));
                    lift.function(f)?;
                }
            }
            _ => {}
        }
    }
    lift.module = None;
    lift.in_impl = false;
    lift.block(&mut p.body)?;
    p.items.extend(lift.items);
    Ok(())
}

/// Qualify field reads inside a lambda with the *enclosing* receiver before
/// the lambda gains a receiver of its own to hold its environment.
struct ExplicitReceiver;
impl Visit for ExplicitReceiver {
    fn expr(&mut self, expression: &mut Expr) -> Result<(), Diagnostic> {
        if let ExprKind::Field { receiver, .. } = &mut expression.kind
            && receiver.is_none()
        {
            *receiver = Some(Box::new(var("#receiver", expression.span)));
        }
        visit::walk_expr(self, expression)
    }
}
