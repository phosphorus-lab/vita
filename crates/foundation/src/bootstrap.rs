// Compile scalar runtime functions before managed Vita storage is available.
// The ordinary Vita parser supplies the AST. The foundation checker supplies
// by-value typing, checked arithmetic, control flow and the call graph.
use crate::{
    check,
    diagnostic::{Diagnostic, Span},
    ir::{Binary, Program, Scalar, Type},
    syntax as s,
};
use vita_parser::ast as a;

fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Span { line: 1, column: 1 }, message)
}

fn ty(t: &a::Type) -> Result<Type, Diagnostic> {
    match t {
        a::Type::Unit => Ok(Type::Unit),
        a::Type::Named { path, args } if path.len() == 1 && args.is_empty() => {
            let scalar = match path[0].as_str() {
                "i128" => Scalar::Integer {
                    signed: true,
                    bits: 128,
                },
                name => Scalar::parse(name)
                    .ok_or_else(|| error(format!("unsupported bootstrap type {name}")))?,
            };
            Ok(Type::Scalar(scalar))
        }
        _ => Err(error("bootstrap functions require scalar types")),
    }
}

fn op(b: a::BinaryOp) -> Binary {
    use a::BinaryOp::*;
    match b {
        Add => Binary::Add,
        Sub => Binary::Subtract,
        Mul => Binary::Multiply,
        Div => Binary::Divide,
        Rem => Binary::Remainder,
        Eq => Binary::Equal,
        Ne => Binary::NotEqual,
        Lt => Binary::Less,
        Le => Binary::LessEqual,
        Gt => Binary::Greater,
        Ge => Binary::GreaterEqual,
        And => Binary::And,
        Or => Binary::Or,
    }
}

struct Source {
    lines: Vec<usize>,
    strings: std::cell::RefCell<Vec<String>>,
}

impl Source {
    fn span(&self, s: a::Span) -> Span {
        let line = self.lines.partition_point(|&offset| offset <= s.start);
        Span {
            line,
            column: s.start - self.lines[line - 1] + 1,
        }
    }

    fn expr(&self, e: &a::Expr) -> Result<s::Expression, Diagnostic> {
        use s::ExpressionKind as E;
        let kind = match &e.kind {
            a::ExprKind::Name(n) if n.len() == 1 => E::Name(n[0].clone()),
            a::ExprKind::Literal(a::Literal::Integer(n)) => E::Number(n.clone()),
            a::ExprKind::Literal(a::Literal::Bool(b)) => E::Boolean(*b),
            a::ExprKind::Literal(a::Literal::Unit) => E::Unit,
            a::ExprKind::Binary { left, op: b, right } => E::Binary(
                op(*b),
                Box::new(self.expr(left)?),
                Box::new(self.expr(right)?),
            ),
            a::ExprKind::Unary { op, value } => match op {
                a::UnaryOp::Neg => E::Negate(Box::new(self.expr(value)?)),
                a::UnaryOp::Not => E::Not(Box::new(self.expr(value)?)),
            },
            a::ExprKind::Call { callee, args } => {
                let a::ExprKind::Name(name) = &callee.kind else {
                    return Err(error("expected a named bootstrap function"));
                };
                if name.len() != 1 {
                    return Err(error("unknown bootstrap namespace"));
                }
                if name[0] == "cstr" {
                    let [
                        a::Expr {
                            kind: a::ExprKind::Literal(a::Literal::String(text)),
                            ..
                        },
                    ] = args.as_slice()
                    else {
                        return Err(error("cstr expects a string literal"));
                    };
                    if text.contains('\0') {
                        return Err(error("a C string literal cannot contain NUL"));
                    }
                    let mut strings = self.strings.borrow_mut();
                    let index = if let Some(i) = strings.iter().position(|s| s == text) {
                        i
                    } else {
                        strings.push(text.clone());
                        strings.len() - 1
                    };
                    return Ok(s::Expression {
                        kind: E::Call(format!("@cstring{index}"), vec![]),
                        span: self.span(e.span),
                    });
                }
                E::Call(
                    name[0].clone(),
                    args.iter()
                        .map(|v| self.expr(v))
                        .collect::<Result<_, _>>()?,
                )
            }
            _ => {
                return Err(Diagnostic::new(
                    self.span(e.span),
                    "unsupported bootstrap expression",
                ));
            }
        };
        Ok(s::Expression {
            kind,
            span: self.span(e.span),
        })
    }

    fn block(&self, b: &a::Block, span: Span) -> Result<Vec<s::Statement>, Diagnostic> {
        use s::StatementKind as S;
        let mut body = Vec::new();
        for stmt in &b.statements {
            let span = match stmt {
                a::Stmt::Bind { name_span, .. } => self.span(*name_span),
                a::Stmt::Assign { target, .. } => self.span(target.span),
                _ => span,
            };
            let kind = match stmt {
                a::Stmt::Bind {
                    name, ty: t, value, ..
                } => S::Bind {
                    name: name.clone(),
                    mutable: true,
                    annotation: t.as_ref().map(ty).transpose()?,
                    value: self.expr(value)?,
                },
                a::Stmt::Assign {
                    target,
                    op: a::AssignOp::Set,
                    value,
                } => {
                    let a::ExprKind::Name(path) = &target.kind else {
                        return Err(error("expected scalar binding"));
                    };
                    if path.len() != 1 {
                        return Err(error("expected scalar binding"));
                    }
                    S::Assign {
                        name: path[0].clone(),
                        value: self.expr(value)?,
                    }
                }
                a::Stmt::Expr(e) => S::Evaluate(self.expr(e)?),
                a::Stmt::Return(e) => S::Return(match e {
                    Some(e) => self.expr(e)?,
                    None => s::Expression {
                        kind: s::ExpressionKind::Unit,
                        span,
                    },
                }),
                a::Stmt::If { branches, fallback } if branches.len() == 1 => S::If {
                    condition: self.expr(&branches[0].0)?,
                    then_block: self.block(&branches[0].1, span)?,
                    else_block: fallback
                        .as_ref()
                        .map(|b| self.block(b, span))
                        .transpose()?
                        .unwrap_or_default(),
                },
                a::Stmt::Loop {
                    header: a::LoopHeader::While(cond),
                    body,
                } => S::While {
                    condition: self.expr(cond)?,
                    body: self.block(body, span)?,
                },
                a::Stmt::Break => S::Break,
                a::Stmt::Continue => S::Continue,
                _ => return Err(Diagnostic::new(span, "unsupported bootstrap statement")),
            };
            body.push(s::Statement { kind, span });
        }
        if let Some(t) = &b.tail {
            body.push(s::Statement {
                kind: S::Tail(self.expr(t)?),
                span: self.span(t.span),
            });
        }
        Ok(body)
    }
}

pub fn compile_bootstrap(
    source: &str,
    bindings: &[(&str, &[Scalar], Type)],
) -> Result<(Program, Vec<String>), Diagnostic> {
    compile_bootstrap_with_local_types(source, bindings, &|_, _, _| {})
}

pub fn compile_bootstrap_with_local_types(
    source: &str,
    bindings: &[(&str, &[Scalar], Type)],
    observe: &dyn Fn(&str, Span, &Type),
) -> Result<(Program, Vec<String>), Diagnostic> {
    let src = Source {
        lines: std::iter::once(0)
            .chain(source.match_indices('\n').map(|(i, _)| i + 1))
            .collect(),
        strings: Default::default(),
    };
    let ast =
        vita_parser::parse(source).map_err(|e| Diagnostic::new(src.span(e.span), e.message))?;
    if !ast.body.statements.is_empty() || ast.body.tail.is_some() {
        return Err(error("bootstrap sources may only contain functions"));
    }
    let mut module = s::Module::default();
    let span = Span { line: 1, column: 1 };
    for item in ast.items {
        let a::Item::Function(f) = item else {
            return Err(error("expected a bootstrap function"));
        };
        if !f.generics.is_empty() {
            return Err(error("bootstrap functions require concrete types"));
        }
        let params = f
            .params
            .iter()
            .map(|p| {
                Ok((
                    p.name.clone(),
                    ty(p.ty
                        .as_ref()
                        .ok_or_else(|| error("missing parameter type"))?)?,
                    p.name_span.map_or(span, |s| src.span(s)),
                ))
            })
            .collect::<Result<_, Diagnostic>>()?;
        module.functions.push(s::Function {
            name: f.name,
            generics: vec![],
            parameters: params,
            result: f
                .return_type
                .as_ref()
                .map(ty)
                .transpose()?
                .unwrap_or(Type::Unit),
            body: src.block(&f.body, span)?,
            span,
        });
    }
    // Bindings have no Vita body. The native emitter excludes these signatures
    // when emitting definitions and references the corresponding ABI symbols.
    for (name, params, result) in bindings {
        let kind = match result {
            Type::Unit => s::ExpressionKind::Unit,
            Type::Scalar(Scalar::Bool) => s::ExpressionKind::Boolean(false),
            Type::Scalar(_) => s::ExpressionKind::Number("0".into()),
            _ => return Err(error("invalid bootstrap ABI signature")),
        };
        module.functions.push(s::Function {
            name: (*name).into(),
            generics: vec![],
            parameters: params
                .iter()
                .enumerate()
                .map(|(i, t)| (format!("arg{i}"), Type::Scalar(*t), span))
                .collect(),
            result: result.clone(),
            body: vec![s::Statement {
                kind: s::StatementKind::Return(s::Expression { kind, span }),
                span,
            }],
            span,
        });
    }
    module.functions.push(s::Function {
        name: "main".into(),
        generics: vec![],
        parameters: vec![],
        result: Type::Unit,
        body: vec![],
        span,
    });
    let strings = src.strings.into_inner();
    for index in 0..strings.len() {
        module.functions.push(s::Function {
            name: format!("@cstring{index}"),
            generics: vec![],
            parameters: vec![],
            result: Type::Scalar(Scalar::Usize),
            body: vec![s::Statement {
                kind: s::StatementKind::Return(s::Expression {
                    kind: s::ExpressionKind::Number("0".into()),
                    span,
                }),
                span,
            }],
            span,
        });
    }
    Ok((check::check_with_local_types(module, observe)?, strings))
}
