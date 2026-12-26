//! Checks the private, by-value runtime subset using the shared parser and Checked IR.
use std::collections::HashMap;
use vita_core::{
    diagnostic::{Diagnostic, Span},
    ir::{self, Binary, Expression, ExpressionKind, Scalar, Type},
};
use vita_parser::ast::{self as ast, ExprKind, Literal, Stmt, UnaryOp};

const START: Span = Span::new(1, 1);
const BOOL: Type = Type::Scalar(Scalar::Bool);
const WORD: Type = Type::Scalar(Scalar::Usize);

fn error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(START, message)
}

struct SourceLines(Vec<usize>);

impl SourceLines {
    fn span(&self, span: ast::Span) -> Span {
        let line = self.0.partition_point(|&offset| offset <= span.start);
        Span {
            line,
            column: span.start - self.0[line - 1] + 1,
            source: 0,
        }
    }
}

struct Signature {
    parameters: Vec<Type>,
    result: Type,
}

struct Context<'a> {
    source: SourceLines,
    observe: &'a dyn Fn(&str, Span, &Type),
    signatures: Vec<Signature>,
    names: HashMap<String, usize>,
    strings: Vec<String>,
}

impl Context<'_> {
    fn declare(&mut self, name: &str, signature: Signature) -> Result<(), Diagnostic> {
        if matches!(name, "print" | "cstr" | "main") {
            return Err(error(format!("reserved bootstrap function name `{name}`")));
        }
        if self
            .names
            .insert(name.into(), self.signatures.len())
            .is_some()
        {
            return Err(error(format!("duplicate function `{name}`")));
        }
        self.signatures.push(signature);
        Ok(())
    }

    fn function(&self, name: &str, span: Span) -> Result<usize, Diagnostic> {
        self.names
            .get(name)
            .copied()
            .ok_or_else(|| Diagnostic::new(span, format!("unknown function `{name}`")))
    }
}

pub(super) fn compile(
    source: &str,
    bindings: &[(&str, &[Scalar], Type)],
    observe: &dyn Fn(&str, Span, &Type),
) -> Result<(ir::Program, Vec<String>), Diagnostic> {
    let mut context = Context {
        source: SourceLines(
            std::iter::once(0)
                .chain(source.match_indices('\n').map(|(index, _)| index + 1))
                .collect(),
        ),
        observe,
        signatures: Vec::new(),
        names: HashMap::new(),
        strings: Vec::new(),
    };
    let ast = vita_parser::parse(source)
        .map_err(|e| Diagnostic::new(context.source.span(e.span), e.message))?;
    if !ast.body.statements.is_empty() || ast.body.tail.is_some() {
        return Err(error("bootstrap sources may only contain functions"));
    }
    let mut definitions = Vec::new();
    for item in &ast.items {
        let ast::Item::Function(function) = item else {
            return Err(error("expected a bootstrap function"));
        };
        if !function.generics.is_empty() {
            return Err(error("bootstrap functions require concrete types"));
        }
        let parameters = function
            .params
            .iter()
            .map(|parameter| {
                if parameter.variadic.is_some() {
                    return Err(error("bootstrap functions require fixed parameter lists"));
                }
                let ty = ty(parameter
                    .ty
                    .as_ref()
                    .ok_or_else(|| error("missing parameter type"))?)?;
                if ty == Type::Unit {
                    let span = parameter
                        .name_span
                        .map_or(START, |span| context.source.span(span));
                    return Err(Diagnostic::new(
                        span,
                        "bootstrap parameters require a scalar type",
                    ));
                }
                Ok(ty)
            })
            .collect::<Result<_, _>>()?;
        let result = function
            .return_type
            .as_ref()
            .map(ty)
            .transpose()?
            .unwrap_or(Type::Unit);
        context.declare(&function.name, Signature { parameters, result })?;
        definitions.push(function);
    }
    for (name, parameters, result) in bindings {
        if !matches!(result, Type::Unit | Type::Scalar(_)) {
            return Err(error("invalid bootstrap ABI signature"));
        }
        context.declare(
            name,
            Signature {
                parameters: parameters.iter().copied().map(Type::Scalar).collect(),
                result: result.clone(),
            },
        )?;
    }
    let entry = context.signatures.len();
    context.declare(
        "@entry",
        Signature {
            parameters: vec![],
            result: Type::Unit,
        },
    )?;

    // The emitter uses the function indices for both local definitions and ABI symbols.
    // ABI declarations, the synthetic entry point and C strings are never emitted here.
    let mut functions = Vec::new();
    let mut graph = Vec::new();
    for (index, definition) in definitions.iter().enumerate() {
        let signature = &context.signatures[index];
        let parameter_types = signature.parameters.clone();
        let result = signature.result.clone();
        let mut checker = Checker {
            context: &mut context,
            result: result.clone(),
            scopes: vec![HashMap::new()],
            locals: Vec::new(),
            calls: Vec::new(),
            loops: 0,
        };
        let mut parameters = Vec::new();
        for (parameter, ty) in definition.params.iter().zip(parameter_types) {
            let span = parameter
                .name_span
                .map_or(START, |span| checker.context.source.span(span));
            parameters.push(checker.bind(&parameter.name, ty, false, span)?);
        }
        let mut body = checker.block(Some(&definition.body), true)?;
        if !body.returns {
            if result != Type::Unit {
                return Err(error("not every path returns a value"));
            }
            body.statements.push(ir::Statement::Return(unit(START)));
            body.returns = true;
        }
        graph.push(checker.calls);
        functions.push(ir::Function {
            name: definition.name.clone(),
            parameters,
            receiver: false,
            result,
            locals: checker.locals,
            body,
        });
    }
    for (name, parameters, result) in bindings {
        let locals: Vec<_> = parameters
            .iter()
            .enumerate()
            .map(|(index, scalar)| {
                let name = format!("arg{index}");
                let ty = Type::Scalar(*scalar);
                observe(&name, START, &ty);
                ir::Local {
                    name,
                    ty,
                    mutable: false,
                    drop: None,
                }
            })
            .collect();
        functions.push(stub((*name).into(), result.clone(), locals));
    }
    functions.push(stub("@entry".into(), Type::Unit, vec![]));
    for index in 0..context.strings.len() {
        functions.push(stub(format!("@cstring{index}"), WORD, vec![]));
    }
    graph.resize_with(functions.len(), Vec::new);
    let mut states = vec![0; graph.len()];
    for index in 0..graph.len() {
        reject_cycles(index, &graph, &mut states)?;
    }
    Ok((
        ir::Program {
            source_files: Vec::new(),
            structs: vec![],
            functions,
            entry,
        },
        context.strings,
    ))
}

fn stub(name: String, result: Type, locals: Vec<ir::Local>) -> ir::Function {
    let kind = match result {
        Type::Unit => ExpressionKind::Unit,
        BOOL => ExpressionKind::Boolean(false),
        _ => ExpressionKind::Integer(0),
    };
    ir::Function {
        name,
        parameters: (0..locals.len()).collect(),
        receiver: false,
        body: ir::Block {
            statements: vec![ir::Statement::Return(Expression {
                ty: result.clone(),
                kind,
                span: START,
            })],
            locals: vec![],
            returns: true,
        },
        result,
        locals,
    }
}

fn reject_cycles(index: usize, graph: &[Vec<usize>], states: &mut [u8]) -> Result<(), Diagnostic> {
    if states[index] == 1 {
        return Err(error(
            "recursive calls are unsupported in runtime bootstrap functions",
        ));
    }
    if states[index] == 2 {
        return Ok(());
    }
    states[index] = 1;
    for &callee in &graph[index] {
        reject_cycles(callee, graph, states)?;
    }
    states[index] = 2;
    Ok(())
}

fn unit(span: Span) -> Expression {
    Expression {
        ty: Type::Unit,
        kind: ExpressionKind::Unit,
        span,
    }
}

fn call_name(callee: &ast::Expr) -> Result<&str, Diagnostic> {
    let ExprKind::Name(path) = &callee.kind else {
        return Err(error("expected a named bootstrap function"));
    };
    path_name(path).ok_or_else(|| error("unknown bootstrap namespace"))
}

fn path_name(path: &[String]) -> Option<&str> {
    match path {
        [name] => Some(name),
        _ => None,
    }
}

struct Checker<'a, 'source> {
    context: &'a mut Context<'source>,
    result: Type,
    scopes: Vec<HashMap<String, usize>>,
    locals: Vec<ir::Local>,
    calls: Vec<usize>,
    loops: usize,
}

impl Checker<'_, '_> {
    fn bind(
        &mut self,
        name: &str,
        ty: Type,
        mutable: bool,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        let scope = self.scopes.last_mut().unwrap();
        if scope.contains_key(name) {
            return Err(Diagnostic::new(
                span,
                format!("duplicate local `{name}` in the same scope"),
            ));
        }
        let index = self.locals.len();
        (self.context.observe)(name, span, &ty);
        scope.insert(name.into(), index);
        self.locals.push(ir::Local {
            name: name.into(),
            ty,
            mutable,
            drop: None,
        });
        Ok(index)
    }

    fn local(&self, name: &str, span: Span) -> Result<usize, Diagnostic> {
        let index = self
            .scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
            .ok_or_else(|| {
                Diagnostic::new(span, format!("unknown or out-of-scope local `{name}`"))
            })?;
        (self.context.observe)(name, span, &self.locals[index].ty);
        Ok(index)
    }

    fn statement_span(&self, statement: &Stmt) -> Span {
        match statement {
            Stmt::Bind { name_span, .. } => self.context.source.span(*name_span),
            Stmt::Assign { target, .. } => self.context.source.span(target.span),
            _ => START,
        }
    }

    fn block(
        &mut self,
        block: Option<&ast::Block>,
        tail_allowed: bool,
    ) -> Result<ir::Block, Diagnostic> {
        self.scopes.push(HashMap::new());
        let mut statements = Vec::new();
        let mut returns = false;
        if let Some(block) = block {
            for (position, statement) in block.statements.iter().enumerate() {
                let span = self.statement_span(statement);
                if returns {
                    return Err(Diagnostic::new(span, "unreachable statement"));
                }
                let tail =
                    tail_allowed && block.tail.is_none() && position + 1 == block.statements.len();
                let (statement, terminal) = self.statement(statement, span, tail)?;
                statements.push(statement);
                returns = terminal;
            }
            if let Some(value) = &block.tail {
                let span = self.context.source.span(value.span);
                if returns {
                    return Err(Diagnostic::new(span, "unreachable statement"));
                }
                if !tail_allowed {
                    return Err(Diagnostic::new(
                        span,
                        "a trailing expression without `;` is only allowed as the function result",
                    ));
                }
                statements.push(self.returning(Some(value), span)?);
                returns = true;
            }
        }
        let mut locals: Vec<_> = self.scopes.pop().unwrap().into_values().collect();
        locals.sort_unstable();
        Ok(ir::Block {
            statements,
            locals,
            returns,
        })
    }

    fn returning(
        &mut self,
        value: Option<&ast::Expr>,
        span: Span,
    ) -> Result<ir::Statement, Diagnostic> {
        let result = self.result.clone();
        let value = match value {
            Some(value) => self.expression(value, Some(&result))?,
            None => expect(unit(span), Some(&result))?,
        };
        Ok(ir::Statement::Return(value))
    }

    fn statement(
        &mut self,
        statement: &Stmt,
        span: Span,
        tail: bool,
    ) -> Result<(ir::Statement, bool), Diagnostic> {
        use ir::Statement as Checked;
        Ok(match statement {
            Stmt::Bind {
                name,
                ty: annotation,
                value,
                ..
            } => {
                let annotation = annotation.as_ref().map(ty).transpose()?;
                let value = self.expression(value, annotation.as_ref())?;
                if value.ty == Type::Unit {
                    return Err(Diagnostic::new(
                        span,
                        "unit-valued bindings are not implemented; use a call statement",
                    ));
                }
                let local = self.bind(name, value.ty.clone(), true, span)?;
                (Checked::Initialize { local, value }, false)
            }
            Stmt::Assign {
                target,
                op: ast::AssignOp::Set,
                value,
            } => {
                let ExprKind::Name(path) = &target.kind else {
                    return Err(error("expected scalar binding"));
                };
                let name = path_name(path).ok_or_else(|| error("expected scalar binding"))?;
                let local = self.local(name, span)?;
                if !self.locals[local].mutable {
                    return Err(Diagnostic::new(
                        span,
                        format!("cannot assign to immutable local `{name}`"),
                    ));
                }
                let ty = self.locals[local].ty.clone();
                let value = self.expression(value, Some(&ty))?;
                (Checked::Assign { local, value }, false)
            }
            Stmt::Return(value) => (self.returning(value.as_ref(), span)?, true),
            Stmt::Expr(value) => {
                if let ExprKind::Call { callee, args } = &value.kind
                    && call_name(callee)? == "print"
                {
                    let [argument] = args.as_slice() else {
                        return Err(Diagnostic::new(span, "`print` takes exactly one argument"));
                    };
                    let value = self.expression(argument, None)?;
                    if value.ty.scalar().is_none() {
                        return Err(Diagnostic::new(
                            span,
                            "`print` supports only integer and bool values",
                        ));
                    }
                    (
                        Checked::Print {
                            value,
                            newline: true,
                        },
                        false,
                    )
                } else {
                    (Checked::Evaluate(self.expression(value, None)?), false)
                }
            }
            Stmt::If { branches, fallback }
                if let [(condition, then_block)] = branches.as_slice() =>
            {
                let condition = self.expression(condition, Some(&BOOL))?;
                let then_block = self.block(Some(then_block), tail)?;
                let else_block = self.block(fallback.as_ref(), tail)?;
                let returns = then_block.returns && else_block.returns;
                (
                    Checked::If {
                        condition,
                        then_block,
                        else_block,
                    },
                    returns,
                )
            }
            Stmt::Loop {
                header: ast::LoopHeader::While(condition),
                body,
            } => {
                let condition = self.expression(condition, Some(&BOOL))?;
                self.loops += 1;
                let body = self.block(Some(body), false)?;
                self.loops -= 1;
                (
                    Checked::While {
                        condition,
                        body,
                        span,
                    },
                    false,
                )
            }
            Stmt::Break | Stmt::Continue => {
                let (keyword, jump) = match statement {
                    Stmt::Break => ("break", Checked::Break),
                    _ => ("continue", Checked::Continue),
                };
                if self.loops == 0 {
                    return Err(Diagnostic::new(
                        span,
                        format!("`{keyword}` outside of a loop"),
                    ));
                }
                (jump, true)
            }
            _ => return Err(Diagnostic::new(span, "unsupported bootstrap statement")),
        })
    }

    fn hint(&self, source: &ast::Expr) -> Result<Option<Type>, Diagnostic> {
        let span = self.context.source.span(source.span);
        Ok(match &source.kind {
            ExprKind::Literal(Literal::Integer(raw)) => number(raw, span)?.1.map(Type::Scalar),
            ExprKind::Literal(Literal::Bool(_)) => Some(BOOL),
            ExprKind::Literal(Literal::Unit) => Some(Type::Unit),
            ExprKind::Name(path) if let Some(name) = path_name(path) => {
                Some(self.locals[self.local(name, span)?].ty.clone())
            }
            ExprKind::Unary {
                op: UnaryOp::Neg,
                value,
            } => self.hint(value)?,
            ExprKind::Unary {
                op: UnaryOp::Not, ..
            } => Some(BOOL),
            ExprKind::Binary {
                op: operation,
                left,
                right,
            } if op(*operation).arithmetic() => self.hint(left)?.or(self.hint(right)?),
            ExprKind::Binary { .. } => Some(BOOL),
            ExprKind::Call { callee, args } => match call_name(callee)? {
                "cstr" => {
                    c_string(args)?;
                    Some(WORD)
                }
                "Ok" | "Err" => None,
                name => Some(
                    self.context.signatures[self.context.function(name, span)?]
                        .result
                        .clone(),
                ),
            },
            _ => return Err(Diagnostic::new(span, "unsupported bootstrap expression")),
        })
    }

    fn expression(
        &mut self,
        source: &ast::Expr,
        expected: Option<&Type>,
    ) -> Result<Expression, Diagnostic> {
        let span = self.context.source.span(source.span);
        let expression = match &source.kind {
            ExprKind::Literal(Literal::Integer(raw)) => literal(raw, false, expected, span)?,
            ExprKind::Literal(Literal::Bool(value)) => Expression {
                ty: BOOL,
                kind: ExpressionKind::Boolean(*value),
                span,
            },
            ExprKind::Literal(Literal::Unit) => unit(span),
            ExprKind::Name(path) if let Some(name) = path_name(path) => {
                let local = self.local(name, span)?;
                Expression {
                    ty: self.locals[local].ty.clone(),
                    kind: ExpressionKind::Local(local),
                    span,
                }
            }
            ExprKind::Unary {
                op: UnaryOp::Neg,
                value,
            } => {
                if let ExprKind::Literal(Literal::Integer(raw)) = &value.kind {
                    literal(raw, true, expected, span)?
                } else {
                    let value = self.expression(value, expected)?;
                    if !matches!(value.ty, Type::Scalar(scalar) if scalar != Scalar::Bool) {
                        return Err(Diagnostic::new(span, "negation requires an integer"));
                    }
                    Expression {
                        ty: value.ty.clone(),
                        kind: ExpressionKind::CheckedNegate(Box::new(value)),
                        span,
                    }
                }
            }
            ExprKind::Unary {
                op: UnaryOp::Not,
                value,
            } => {
                let value = self.expression(value, Some(&BOOL))?;
                Expression {
                    ty: BOOL,
                    kind: ExpressionKind::Not(Box::new(value)),
                    span,
                }
            }
            ExprKind::Binary {
                op: operation,
                left,
                right,
            } => self.binary(op(*operation), left, right, expected, span)?,
            ExprKind::Call { callee, args } => {
                let name = call_name(callee)?;
                self.call(name, args, span)?
            }
            _ => return Err(Diagnostic::new(span, "unsupported bootstrap expression")),
        };
        expect(expression, expected)
    }

    fn binary(
        &mut self,
        operation: Binary,
        left: &ast::Expr,
        right: &ast::Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let operand_type = if operation.logical() {
            BOOL
        } else {
            self.hint(left)?
                .or(self.hint(right)?)
                .or_else(|| {
                    expected
                        .filter(|_| operation.arithmetic() || operation.bitwise())
                        .cloned()
                })
                .ok_or_else(|| {
                    Diagnostic::new(
                        span,
                        "operator needs typed operands; annotate a literal or binding",
                    )
                })?
        };
        let Some(scalar) = operand_type.scalar() else {
            return Err(Diagnostic::new(
                span,
                "operators currently require scalar operands",
            ));
        };
        if (operation.bitwise() && !scalar.integer())
            || (scalar == Scalar::Bool
                && !matches!(
                    operation,
                    Binary::Equal | Binary::NotEqual | Binary::And | Binary::Or
                ))
        {
            return Err(Diagnostic::new(
                span,
                "this operator requires integer operands",
            ));
        }
        let left = Box::new(self.expression(left, Some(&operand_type))?);
        let right = Box::new(self.expression(right, Some(&operand_type))?);
        let (ty, kind) = if operation.arithmetic() || operation.bitwise() {
            (
                operand_type,
                ExpressionKind::CheckedBinary {
                    operation,
                    left,
                    right,
                },
            )
        } else if operation.logical() {
            (
                BOOL,
                ExpressionKind::Logical {
                    operation,
                    left,
                    right,
                },
            )
        } else {
            (
                BOOL,
                ExpressionKind::Compare {
                    operation,
                    left,
                    right,
                },
            )
        };
        Ok(Expression { ty, kind, span })
    }

    fn call(
        &mut self,
        name: &str,
        args: &[ast::Expr],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if name == "cstr" {
            let text = c_string(args)?;
            let strings = &mut self.context.strings;
            let index = strings.iter().position(|s| s == text).unwrap_or_else(|| {
                strings.push(text.to_owned());
                strings.len() - 1
            });
            let function = self.context.signatures.len() + index;
            self.calls.push(function);
            return Ok(Expression {
                ty: WORD,
                kind: ExpressionKind::Call {
                    function,
                    arguments: vec![],
                },
                span,
            });
        }
        if self.local(name, span).is_ok() {
            return Err(Diagnostic::new(
                span,
                "calling a local value is not supported",
            ));
        }
        let function = self.context.function(name, span)?;
        let signature = &self.context.signatures[function];
        if signature.parameters.len() != args.len() {
            return Err(Diagnostic::new(
                span,
                format!("wrong number of arguments to `{name}`"),
            ));
        }
        let parameters = signature.parameters.clone();
        let ty = signature.result.clone();
        let arguments = args
            .iter()
            .zip(&parameters)
            .map(|(arg, ty)| self.expression(arg, Some(ty)))
            .collect::<Result<_, _>>()?;
        self.calls.push(function);
        Ok(Expression {
            ty,
            kind: ExpressionKind::Call {
                function,
                arguments,
            },
            span,
        })
    }
}

fn c_string(args: &[ast::Expr]) -> Result<&str, Diagnostic> {
    let [
        ast::Expr {
            kind: ExprKind::Literal(Literal::String(text)),
            ..
        },
    ] = args
    else {
        return Err(error("cstr expects a string literal"));
    };
    if text.contains('\0') {
        return Err(error("a C string literal cannot contain NUL"));
    }
    Ok(text)
}

fn expect(expression: Expression, expected: Option<&Type>) -> Result<Expression, Diagnostic> {
    if let Some(expected) = expected
        && expression.ty != *expected
    {
        return Err(Diagnostic::new(
            expression.span,
            format!("expected {expected}, found {}", expression.ty),
        ));
    }
    Ok(expression)
}

fn ty(t: &ast::Type) -> Result<Type, Diagnostic> {
    match t {
        ast::Type::Unit => Ok(Type::Unit),
        ast::Type::Named { path, args } if path.len() == 1 && args.is_empty() => {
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

fn op(b: ast::BinaryOp) -> Binary {
    use ast::BinaryOp::*;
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
        BitOr => Binary::BitOr,
        BitXor => Binary::BitXor,
        BitAnd => Binary::BitAnd,
        ShiftLeft => Binary::ShiftLeft,
        ShiftRight => Binary::ShiftRight,
    }
}

fn literal(
    raw: &str,
    negative: bool,
    expected: Option<&Type>,
    span: Span,
) -> Result<Expression, Diagnostic> {
    let (magnitude, suffix) = number(raw, span)?;
    let scalar = suffix
        .or_else(|| expected.and_then(Type::scalar))
        .ok_or_else(|| {
            Diagnostic::new(
                span,
                "integer literal requires a type annotation, suffix, or typed context",
            )
        })?;
    if scalar == Scalar::Bool {
        return Err(Diagnostic::new(
            span,
            "integer literal cannot have type bool",
        ));
    }
    let value = if negative { -magnitude } else { magnitude };
    if !scalar.fits(value) {
        return Err(Diagnostic::new(
            span,
            format!("integer literal is outside the range of {scalar}"),
        ));
    }
    Ok(Expression {
        ty: Type::Scalar(scalar),
        kind: ExpressionKind::Integer(value),
        span,
    })
}

fn number(raw: &str, span: Span) -> Result<(i128, Option<Scalar>), Diagnostic> {
    let split = raw
        .find(|character: char| !character.is_ascii_digit() && character != '_')
        .unwrap_or(raw.len());
    let digits = &raw[..split];
    for (index, character) in digits.bytes().enumerate() {
        if character == b'_'
            && (index == 0
                || index + 1 == digits.len()
                || !digits.as_bytes()[index - 1].is_ascii_digit()
                || !digits.as_bytes()[index + 1].is_ascii_digit())
        {
            return Err(Diagnostic::new(
                span,
                "numeric separators must appear between digits",
            ));
        }
    }
    let value = digits
        .replace("_", "")
        .parse::<i128>()
        .map_err(|_| Diagnostic::new(span, "integer literal is too large or malformed"))?;
    let suffix = if split == raw.len() {
        None
    } else {
        Some(
            Scalar::parse(&raw[split..])
                .filter(|scalar| *scalar != Scalar::Bool)
                .ok_or_else(|| Diagnostic::new(span, "unsupported integer suffix"))?,
        )
    };
    Ok((value, suffix))
}
