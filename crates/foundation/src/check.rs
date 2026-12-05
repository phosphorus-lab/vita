use crate::diagnostic::{Diagnostic, Span};
use crate::ir::{self, Binary, Expression, ExpressionKind, Scalar, Type};
use crate::syntax;
use std::cell::RefCell;
use std::collections::HashMap;

const INSTANCE_LIMIT: usize = 256;

/// Replaces names of type parameters (parsed as struct names) with opaque `Param` types.
fn generalize(ty: &Type, generics: &[(String, bool)]) -> Type {
    if let Type::Struct { name, fields } = ty
        && fields.is_empty()
        && let Some((_, copy)) = generics.iter().find(|(other, _)| other == name)
    {
        return Type::Param {
            name: name.clone(),
            copy: *copy,
        };
    }
    ty.clone()
}

/// Replaces opaque `Param` types with the types they are bound to.
fn instantiate(ty: &Type, bindings: &[(String, Type)]) -> Type {
    if let Type::Param { name, .. } = ty
        && let Some((_, bound)) = bindings.iter().find(|(other, _)| other == name)
    {
        return bound.clone();
    }
    ty.clone()
}

struct Signature {
    generics: Vec<(String, bool)>,
    parameters: Vec<Type>,
    result: Type,
}

fn enums(
    definitions: &[syntax::Enum],
    structs: &[ir::StructDefinition],
) -> Result<Vec<Type>, Diagnostic> {
    let mut output: Vec<Type> = Vec::new();
    for definition in definitions {
        if output
            .iter()
            .any(|other| other.to_string() == definition.name)
            || structs.iter().any(|other| other.name == definition.name)
        {
            return Err(Diagnostic::new(
                definition.span,
                format!("duplicate type `{}`", definition.name),
            ));
        }
        if definition.variants.is_empty() {
            return Err(Diagnostic::new(
                definition.span,
                "empty enums are not supported",
            ));
        }
        let mut variants: Vec<(String, Vec<Scalar>)> = Vec::new();
        for (name, fields, span) in &definition.variants {
            if variants.iter().any(|(other, _)| other == name) {
                return Err(Diagnostic::new(
                    *span,
                    format!("duplicate variant `{name}`"),
                ));
            }
            let fields = fields
                .iter()
                .map(|ty| {
                    ty.scalar().ok_or_else(|| {
                        Diagnostic::new(
                            *span,
                            "enum payloads currently support only integer and bool types",
                        )
                    })
                })
                .collect::<Result<_, _>>()?;
            variants.push((name.clone(), fields));
        }
        output.push(Type::Enum {
            name: definition.name.clone(),
            variants,
        });
    }
    Ok(output)
}

fn structs(definitions: &[syntax::Struct]) -> Result<Vec<ir::StructDefinition>, Diagnostic> {
    let mut output: Vec<ir::StructDefinition> = Vec::new();
    for definition in definitions {
        if output.iter().any(|other| other.name == definition.name) {
            return Err(Diagnostic::new(
                definition.span,
                format!("duplicate struct `{}`", definition.name),
            ));
        }
        let mut fields: Vec<(String, Scalar)> = Vec::new();
        for (name, ty, span) in &definition.fields {
            if fields.iter().any(|(other, _)| other == name) {
                return Err(Diagnostic::new(*span, format!("duplicate field `{name}`")));
            }
            let Type::Scalar(scalar) = ty else {
                return Err(Diagnostic::new(
                    *span,
                    "struct fields currently support only integer and bool types",
                ));
            };
            fields.push((name.clone(), *scalar));
        }
        output.push(ir::StructDefinition {
            name: definition.name.clone(),
            fields,
        });
    }
    Ok(output)
}

fn resolve(
    ty: &Type,
    structs: &[ir::StructDefinition],
    enums: &[Type],
    span: Span,
) -> Result<Type, Diagnostic> {
    let Type::Struct { name, .. } = ty else {
        return Ok(ty.clone());
    };
    if let Some(enumeration) = enums.iter().find(|other| other.to_string() == *name) {
        return Ok(enumeration.clone());
    }
    let definition = structs
        .iter()
        .find(|definition| definition.name == *name)
        .ok_or_else(|| Diagnostic::new(span, format!("unknown type `{name}`")))?;
    Ok(Type::Struct {
        name: name.clone(),
        fields: definition
            .fields
            .iter()
            .map(|(_, scalar)| *scalar)
            .collect(),
    })
}

pub fn check(module: syntax::Module) -> Result<ir::Program, Diagnostic> {
    check_with_local_types(module, &|_, _, _| {})
}

pub(crate) fn check_with_local_types(
    module: syntax::Module,
    observe: &dyn Fn(&str, Span, &Type),
) -> Result<ir::Program, Diagnostic> {
    let structs = structs(&module.structs)?;
    let enums = enums(&module.enums, &structs)?;
    let mut functions = module.functions;
    for function in &functions {
        if let Some(owner) = function.name.strip_suffix("::drop") {
            match module.structs.iter().find(|other| other.name == owner) {
                None => {
                    return Err(Diagnostic::new(
                        function.span,
                        format!("`Drop` is only supported for structs; `{owner}` is not a struct"),
                    ));
                }
                Some(definition) if definition.copy => {
                    return Err(Diagnostic::new(
                        function.span,
                        format!("`{owner}` derives `Copy` and cannot implement `Drop`"),
                    ));
                }
                Some(_) => {}
            }
        }
    }
    for function in &mut functions {
        for (_, ty, span) in &mut function.parameters {
            *ty = resolve(&generalize(ty, &function.generics), &structs, &enums, *span)?;
        }
        function.result = resolve(
            &generalize(&function.result, &function.generics),
            &structs,
            &enums,
            function.span,
        )?;
    }
    let mut names = HashMap::new();
    let mut signatures = Vec::new();
    for (index, function) in functions.iter().enumerate() {
        if function.name == "print" {
            return Err(Diagnostic::new(
                function.span,
                "`print` is a built-in and cannot be redefined",
            ));
        }
        if names.insert(function.name.clone(), index).is_some() {
            return Err(Diagnostic::new(
                function.span,
                format!("duplicate function `{}`", function.name),
            ));
        }
        for (_, ty, span) in &function.parameters {
            if !matches!(
                ty,
                Type::Scalar(_)
                    | Type::Slice(..)
                    | Type::Struct { .. }
                    | Type::Enum { .. }
                    | Type::Param { .. }
            ) {
                return Err(Diagnostic::new(
                    *span,
                    "parameters currently support only scalars, structs, enums, slices and type parameters",
                ));
            }
        }
        if !matches!(
            function.result,
            Type::Scalar(_)
                | Type::Unit
                | Type::Struct { .. }
                | Type::Enum { .. }
                | Type::Param { .. }
        ) {
            return Err(Diagnostic::new(
                function.span,
                "returning arrays or references is not implemented yet",
            ));
        }
        signatures.push(Signature {
            generics: function.generics.clone(),
            parameters: function
                .parameters
                .iter()
                .map(|(_, ty, _)| ty.clone())
                .collect(),
            result: function.result.clone(),
        });
    }
    let entry = *names
        .get("main")
        .ok_or_else(|| Diagnostic::new(Span { line: 1, column: 1 }, "missing `fn main`"))?;
    if !functions[entry].generics.is_empty() {
        return Err(Diagnostic::new(
            functions[entry].span,
            "main must not be generic",
        ));
    }
    if !signatures[entry].parameters.is_empty() {
        return Err(Diagnostic::new(
            functions[entry].span,
            "main must not have parameters",
        ));
    }
    if matches!(
        signatures[entry].result,
        Type::Struct { .. } | Type::Enum { .. }
    ) {
        return Err(Diagnostic::new(
            functions[entry].span,
            "main must return an integer, bool or ()",
        ));
    }
    let instances = RefCell::new(Vec::<(usize, Vec<Type>)>::new());
    let body_of =
        |index: usize, types: Option<&[Type]>| -> Result<(ir::Function, Vec<usize>), Diagnostic> {
            let function = &functions[index];
            let bindings: Vec<(String, Type)> = match types {
                Some(types) => function
                    .generics
                    .iter()
                    .map(|(name, _)| name.clone())
                    .zip(types.iter().cloned())
                    .collect(),
                None => Vec::new(),
            };
            let result = instantiate(&function.result, &bindings);
            let mut checker = Checker {
                observe,
                signatures: &signatures,
                names: &names,
                structs: &structs,
                enums: &enums,
                result: result.clone(),
                scopes: vec![HashMap::new()],
                locals: Vec::new(),
                calls: Vec::new(),
                loops: Vec::new(),
                generics: function.generics.clone(),
                bindings,
                generic: types.is_none(),
                instances: &instances,
                moved: Vec::new(),
                depths: Vec::new(),
                loop_scopes: Vec::new(),
                destructor_self: function.name.ends_with("::drop").then_some(0),
                pending_moves: false,
            };
            let mut parameters = Vec::new();
            for (name, ty, span) in &function.parameters {
                let ty = instantiate(ty, &checker.bindings);
                parameters.push(checker.bind(name, ty, false, *span)?);
            }
            let mut body = checker.block(&function.body, true)?;
            if !body.returns {
                if result != Type::Unit {
                    return Err(Diagnostic::new(
                        function.span,
                        "not every path returns a value",
                    ));
                }
                for local in checker.live(0) {
                    body.statements.push(ir::Statement::Drop(local));
                }
                body.statements.push(ir::Statement::Return(Expression {
                    ty: Type::Unit,
                    kind: ExpressionKind::Unit,
                    span: function.span,
                }));
                body.returns = true;
            }
            let name = match types {
                Some(types) if !types.is_empty() => format!(
                    "{}<{}>",
                    function.name,
                    types
                        .iter()
                        .map(Type::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                _ => function.name.clone(),
            };
            Ok((
                ir::Function {
                    name,
                    parameters,
                    receiver: false,
                    result,
                    locals: checker.locals,
                    body,
                },
                checker.calls,
            ))
        };
    for (index, function) in functions.iter().enumerate() {
        if function.generics.is_empty() {
            instances.borrow_mut().push((index, Vec::new()));
        }
    }
    for (index, function) in functions.iter().enumerate() {
        if !function.generics.is_empty() {
            body_of(index, None)?;
        }
    }
    let mut checked = Vec::new();
    let mut graph = Vec::new();
    let mut spans = Vec::new();
    while checked.len() < instances.borrow().len() {
        let (index, types) = instances.borrow()[checked.len()].clone();
        let (function, calls) = body_of(index, Some(&types))?;
        checked.push(function);
        graph.push(calls);
        spans.push(functions[index].span);
    }
    let entry = instances
        .borrow()
        .iter()
        .position(|(index, _)| *index == entry)
        .unwrap();
    let mut states = vec![0; checked.len()];
    for index in 0..checked.len() {
        reject_cycles(index, &graph, &mut states, &spans)?;
    }
    Ok(ir::Program {
        structs,
        functions: checked,
        entry,
    })
}

fn reject_cycles(
    index: usize,
    graph: &[Vec<usize>],
    states: &mut [u8],
    spans: &[Span],
) -> Result<(), Diagnostic> {
    if states[index] == 1 {
        return Err(Diagnostic::new(
            spans[index],
            "recursion is not supported until a stack/resource policy is specified",
        ));
    }
    if states[index] == 2 {
        return Ok(());
    }
    states[index] = 1;
    for &callee in &graph[index] {
        reject_cycles(callee, graph, states, spans)?;
    }
    states[index] = 2;
    Ok(())
}

struct Checker<'context> {
    observe: &'context dyn Fn(&str, Span, &Type),
    signatures: &'context [Signature],
    names: &'context HashMap<String, usize>,
    structs: &'context [ir::StructDefinition],
    enums: &'context [Type],
    result: Type,
    scopes: Vec<HashMap<String, usize>>,
    locals: Vec<ir::Local>,
    calls: Vec<usize>,
    loops: Vec<bool>,
    generics: Vec<(String, bool)>,
    bindings: Vec<(String, Type)>,
    /// True while checking a generic body with opaque type parameters.
    generic: bool,
    instances: &'context RefCell<Vec<(usize, Vec<Type>)>>,
    moved: Vec<bool>,
    depths: Vec<usize>,
    /// Scope depth at entry of each enclosing loop body.
    loop_scopes: Vec<usize>,
    /// The receiver local of a destructor body; it is never dropped or moved.
    destructor_self: Option<usize>,
    /// A value with a destructor was moved earlier in the current statement.
    pending_moves: bool,
}

impl Checker<'_> {
    /// Destructor instance for values of `ty`, if it implements `Drop`.
    fn destructor_of(&self, ty: &Type) -> Option<usize> {
        let Type::Struct { name, .. } = ty else {
            return None;
        };
        let original = *self.names.get(&format!("{name}::drop"))?;
        self.instances
            .borrow()
            .iter()
            .position(|(index, types)| *index == original && types.is_empty())
    }

    /// Owning locals in `scopes[from..]`, in cleanup order (reverse declaration).
    fn live(&self, from: usize) -> Vec<usize> {
        let mut locals: Vec<usize> = self.scopes[from..]
            .iter()
            .flat_map(|scope| scope.values().copied())
            .filter(|&local| self.locals[local].drop.is_some())
            .collect();
        locals.sort_unstable_by(|left, right| right.cmp(left));
        locals
    }

    /// Evaluates the return value, then drops every live owner before returning.
    fn returning(&mut self, value: &syntax::Expression) -> Result<ir::Statement, Diagnostic> {
        let ty = self.result.clone();
        let value = self.expression(value, Some(&ty))?;
        let live = self.live(0);
        if live.is_empty() {
            return Ok(ir::Statement::Return(value));
        }
        let span = value.span;
        let mut locals = Vec::new();
        let (first, result) = if ty == Type::Unit {
            (ir::Statement::Evaluate(value), ExpressionKind::Unit)
        } else {
            let temporary = self.locals.len();
            self.moved.resize(self.locals.len() + 1, false);
            self.depths.push(self.loops.len());
            self.locals.push(ir::Local {
                name: "return".to_string(),
                ty: ty.clone(),
                mutable: false,
                drop: None,
            });
            locals.push(temporary);
            (
                ir::Statement::Initialize {
                    local: temporary,
                    value,
                },
                ExpressionKind::Local(temporary),
            )
        };
        let mut statements = vec![first];
        statements.extend(live.into_iter().map(ir::Statement::Drop));
        statements.push(ir::Statement::Return(Expression {
            ty,
            kind: result,
            span,
        }));
        Ok(ir::Statement::Block(ir::Block {
            statements,
            locals,
            returns: true,
        }))
    }

    /// Drops the owners declared inside the innermost loop body, then jumps.
    fn leave_loop(&self, jump: ir::Statement) -> ir::Statement {
        let live = self.live(*self.loop_scopes.last().unwrap());
        if live.is_empty() {
            return jump;
        }
        let mut statements: Vec<_> = live.into_iter().map(ir::Statement::Drop).collect();
        statements.push(jump);
        ir::Statement::Block(ir::Block {
            statements,
            locals: Vec::new(),
            returns: true,
        })
    }

    /// Joins move states after two branches; a value is moved if any continuing branch moved it.
    fn merge(&mut self, other: Vec<bool>, other_returns: bool, current_returns: bool) {
        if current_returns {
            self.moved = other;
        } else if !other_returns {
            for (moved, other) in self.moved.iter_mut().zip(other) {
                *moved |= other;
            }
        }
    }

    fn lookup(&self, name: &str, span: Span) -> Result<usize, Diagnostic> {
        let local = self
            .scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name).copied())
            .ok_or_else(|| {
                Diagnostic::new(span, format!("unknown or out-of-scope local `{name}`"))
            })?;
        (self.observe)(name, span, &self.locals[local].ty);
        Ok(local)
    }

    fn mutable_storage(&self, local: usize) -> bool {
        match self.locals[local].ty {
            Type::Array(..) => self.locals[local].mutable,
            Type::Slice(_, exclusive) => exclusive,
            _ => false,
        }
    }

    /// Records which array/slice roots an expression touches and whether exclusively.
    fn uses(&self, expression: &Expression, output: &mut Vec<(usize, bool)>) {
        match &expression.kind {
            ExpressionKind::MutableSlice(local) => output.push((*local, true)),
            ExpressionKind::SharedSlice(local) => output.push((*local, false)),
            ExpressionKind::Local(local) => {
                if let Type::Slice(_, exclusive) = expression.ty {
                    output.push((*local, exclusive));
                }
            }
            ExpressionKind::Length(slice) => self.read(slice, output),
            ExpressionKind::IndexChecked { slice, index }
            | ExpressionKind::IndexProven { slice, index } => {
                self.read(slice, output);
                self.uses(index, output);
            }
            ExpressionKind::Array(values) => {
                values.iter().for_each(|value| self.uses(value, output))
            }
            ExpressionKind::Construct(values) => {
                values.iter().for_each(|value| self.uses(value, output))
            }
            ExpressionKind::Variant { values, .. } => {
                values.iter().for_each(|value| self.uses(value, output))
            }
            ExpressionKind::Try(value, _) => self.uses(value, output),
            ExpressionKind::Field { base, .. } => self.uses(base, output),
            ExpressionKind::Call { arguments, .. } => {
                arguments.iter().for_each(|value| self.uses(value, output))
            }
            ExpressionKind::CheckedNegate(value) | ExpressionKind::Not(value) => {
                self.uses(value, output)
            }
            ExpressionKind::CheckedBinary { left, right, .. }
            | ExpressionKind::Compare { left, right, .. }
            | ExpressionKind::Logical { left, right, .. } => {
                self.uses(left, output);
                self.uses(right, output);
            }
            ExpressionKind::Integer(_)
            | ExpressionKind::Text(_)
            | ExpressionKind::ReadInput { .. }
            | ExpressionKind::Boolean(_)
            | ExpressionKind::Unit
            | ExpressionKind::IncrementProven(_)
            | ExpressionKind::Move(_) => {}
            ExpressionKind::Parallel { .. }
            | ExpressionKind::Time { .. }
            | ExpressionKind::Sync { .. }
            | ExpressionKind::ThreadCount
            | ExpressionKind::Primitive { .. }
            | ExpressionKind::Storage { .. }
            | ExpressionKind::CTextCall { .. }
            | ExpressionKind::ReleaseCells { .. }
            | ExpressionKind::CellRecordNew(_)
            | ExpressionKind::CellRecordField { .. }
            | ExpressionKind::CellMethodCall { .. }
            | ExpressionKind::CellArrayNew(_)
            | ExpressionKind::CheckArrayLength { .. }
            | ExpressionKind::CellArrayLength(_)
            | ExpressionKind::CellArrayIndex { .. }
            | ExpressionKind::CellArraySlice { .. }
            | ExpressionKind::CellNew(_)
            | ExpressionKind::CellRead(_)
            | ExpressionKind::CellAccess { .. }
            | ExpressionKind::BlockValue { .. }
            | ExpressionKind::IfValue { .. } => unreachable!("redesign-only checked IR"),
        }
    }

    fn read(&self, slice: &Expression, output: &mut Vec<(usize, bool)>) {
        match slice.kind {
            ExpressionKind::Local(local)
            | ExpressionKind::SharedSlice(local)
            | ExpressionKind::MutableSlice(local) => output.push((local, false)),
            _ => self.uses(slice, output),
        }
    }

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
        (self.observe)(name, span, &ty);
        scope.insert(name.to_string(), index);
        self.moved.resize(self.locals.len() + 1, false);
        self.depths.push(self.loops.len());
        let drop = if self.destructor_self == Some(index) {
            None
        } else {
            self.destructor_of(&ty)
        };
        if let Some(function) = drop {
            self.calls.push(function);
        }
        self.locals.push(ir::Local {
            name: name.to_string(),
            ty,
            mutable,
            drop,
        });
        Ok(index)
    }

    fn block(
        &mut self,
        statements: &[syntax::Statement],
        tail: bool,
    ) -> Result<ir::Block, Diagnostic> {
        self.scopes.push(HashMap::new());
        let mut output = Vec::new();
        let mut returns = false;
        for (position, statement) in statements.iter().enumerate() {
            if returns {
                return Err(Diagnostic::new(statement.span, "unreachable statement"));
            }
            let in_tail = tail && position + 1 == statements.len();
            let (checked, terminal) = self.statement(statement, in_tail)?;
            output.push(checked);
            returns = terminal;
        }
        if !returns {
            let depth = self.scopes.len() - 1;
            output.extend(self.live(depth).into_iter().map(ir::Statement::Drop));
        }
        let mut locals = self.scopes.pop().unwrap().into_values().collect::<Vec<_>>();
        locals.sort_unstable();
        Ok(ir::Block {
            statements: output,
            locals,
            returns,
        })
    }

    fn statement(
        &mut self,
        statement: &syntax::Statement,
        tail: bool,
    ) -> Result<(ir::Statement, bool), Diagnostic> {
        let span = statement.span;
        self.pending_moves = false;
        Ok(match &statement.kind {
            syntax::StatementKind::Bind {
                name,
                mutable,
                annotation,
                value,
            } => {
                let annotation = annotation
                    .as_ref()
                    .map(|ty| {
                        resolve(
                            &instantiate(&generalize(ty, &self.generics), &self.bindings),
                            self.structs,
                            self.enums,
                            span,
                        )
                    })
                    .transpose()?;
                let checked = self.expression(value, annotation.as_ref())?;
                if matches!(checked.ty, Type::Unit) {
                    return Err(Diagnostic::new(
                        span,
                        "unit-valued bindings are not implemented; use a call statement",
                    ));
                }
                if *mutable
                    && !matches!(
                        checked.ty,
                        Type::Scalar(_) | Type::Array(..) | Type::Struct { .. }
                    )
                {
                    return Err(Diagnostic::new(
                        span,
                        "only scalar, struct and array bindings may be mutable",
                    ));
                }
                if let Type::Slice(_, exclusive) = checked.ty {
                    let root = match checked.kind {
                        ExpressionKind::SharedSlice(local) | ExpressionKind::Local(local) => {
                            Some(local)
                        }
                        _ => None,
                    };
                    if exclusive || root.is_some_and(|local| self.mutable_storage(local)) {
                        return Err(Diagnostic::new(
                            span,
                            "slices of mutable storage cannot be stored in bindings yet",
                        ));
                    }
                }
                if matches!(checked.ty, Type::Array(_, _))
                    && !matches!(checked.kind, ExpressionKind::Array(_))
                {
                    return Err(Diagnostic::new(
                        span,
                        "array copying is not implemented; initialize an array literal or borrow it",
                    ));
                }
                let local = self.bind(name, checked.ty.clone(), *mutable, span)?;
                (
                    ir::Statement::Initialize {
                        local,
                        value: checked,
                    },
                    false,
                )
            }
            syntax::StatementKind::Assign { name, value } => {
                let local = self.lookup(name, span)?;
                if !self.locals[local].mutable {
                    return Err(Diagnostic::new(
                        span,
                        format!("cannot assign to immutable local `{name}`"),
                    ));
                }
                let ty = self.locals[local].ty.clone();
                if !matches!(ty, Type::Scalar(_) | Type::Struct { .. }) {
                    return Err(Diagnostic::new(
                        span,
                        "whole-array assignment is not implemented; assign elements instead",
                    ));
                }
                let value = self.expression(value, Some(&ty))?;
                if self.locals[local].drop.is_none() {
                    (ir::Statement::Assign { local, value }, false)
                } else {
                    self.moved[local] = false;
                    let temporary = self.locals.len();
                    self.moved.resize(self.locals.len() + 1, false);
                    self.depths.push(self.loops.len());
                    self.locals.push(ir::Local {
                        name: "assigned".to_string(),
                        ty: ty.clone(),
                        mutable: false,
                        drop: None,
                    });
                    let span = value.span;
                    (
                        ir::Statement::Block(ir::Block {
                            statements: vec![
                                ir::Statement::Initialize {
                                    local: temporary,
                                    value,
                                },
                                ir::Statement::Drop(local),
                                ir::Statement::Assign {
                                    local,
                                    value: Expression {
                                        ty,
                                        kind: ExpressionKind::Local(temporary),
                                        span,
                                    },
                                },
                            ],
                            locals: vec![temporary],
                            returns: false,
                        }),
                        false,
                    )
                }
            }
            syntax::StatementKind::SetField {
                name,
                field,
                value,
                compound,
            } => {
                let local = self.lookup(name, span)?;
                if !matches!(self.locals[local].ty, Type::Struct { .. }) {
                    return Err(Diagnostic::new(span, format!("`{name}` is not a struct")));
                }
                if !self.locals[local].mutable {
                    return Err(Diagnostic::new(
                        span,
                        format!("cannot assign to a field of immutable local `{name}`"),
                    ));
                }
                if self.moved[local] {
                    return Err(Diagnostic::new(
                        span,
                        format!("use of moved value `{name}`"),
                    ));
                }
                let (index, scalar) = self.field(&self.locals[local].ty.clone(), field, span)?;
                if compound.is_some() && scalar == Scalar::Bool {
                    return Err(Diagnostic::new(
                        span,
                        "arithmetic requires integer operands",
                    ));
                }
                let value = self.expression(value, Some(&Type::Scalar(scalar)))?;
                (
                    ir::Statement::SetField {
                        local,
                        field: index,
                        value,
                        compound: *compound,
                        span,
                    },
                    false,
                )
            }
            syntax::StatementKind::Store {
                slice,
                index,
                value,
                compound,
            } => {
                let syntax::ExpressionKind::Name(name) = &slice.kind else {
                    return Err(Diagnostic::new(
                        span,
                        "element assignment requires a named array or `&mut` slice",
                    ));
                };
                let local = self.lookup(name, span)?;
                let (element, slice) = match self.locals[local].ty {
                    Type::Array(element, _) if self.locals[local].mutable => {
                        (element, ExpressionKind::MutableSlice(local))
                    }
                    Type::Slice(element, true) => (element, ExpressionKind::Local(local)),
                    _ => {
                        return Err(Diagnostic::new(
                            span,
                            format!(
                                "cannot assign through `{name}`; it must be a `let mut` array or a `&mut` slice"
                            ),
                        ));
                    }
                };
                let slice = Expression {
                    ty: Type::Slice(element, true),
                    kind: slice,
                    span,
                };
                let element_type = Type::Scalar(element);
                if compound.is_some() && element == Scalar::Bool {
                    return Err(Diagnostic::new(
                        span,
                        "arithmetic requires integer operands",
                    ));
                }
                let index = self.expression(index, Some(&Type::Scalar(Scalar::Usize)))?;
                let value = self.expression(value, Some(&element_type))?;
                let mut uses = Vec::new();
                self.uses(&index, &mut uses);
                self.uses(&value, &mut uses);
                if uses.contains(&(local, true)) {
                    return Err(Diagnostic::new(
                        span,
                        format!("`{name}` is mutably borrowed while being assigned"),
                    ));
                }
                (
                    ir::Statement::Store {
                        slice,
                        index,
                        value,
                        compound: *compound,
                        span,
                    },
                    false,
                )
            }
            syntax::StatementKind::Tail(value) => {
                if !tail {
                    return Err(Diagnostic::new(
                        span,
                        "a trailing expression without `;` is only allowed as the function result",
                    ));
                }
                (self.returning(value)?, true)
            }
            syntax::StatementKind::Arm(value) => {
                if matches!(&value.kind, syntax::ExpressionKind::Call(name, _) if name == "print") {
                    let syntax::ExpressionKind::Call(name, arguments) = &value.kind else {
                        unreachable!()
                    };
                    let [argument] = arguments.as_slice() else {
                        return Err(Diagnostic::new(span, "`print` takes exactly one argument"));
                    };
                    let _ = name;
                    let value = self.expression(argument, None)?;
                    if !matches!(value.ty, Type::Scalar(_)) {
                        return Err(Diagnostic::new(
                            span,
                            "`print` supports only integer and bool values",
                        ));
                    }
                    (
                        ir::Statement::Print {
                            value,
                            newline: true,
                        },
                        false,
                    )
                } else if tail && self.result != Type::Unit {
                    (self.returning(value)?, true)
                } else {
                    let value = self.expression(value, None)?;
                    if value.ty != Type::Unit {
                        return Err(Diagnostic::new(
                            span,
                            "a value-producing match arm is only allowed as the function result",
                        ));
                    }
                    (ir::Statement::Evaluate(value), false)
                }
            }
            syntax::StatementKind::Match { value, arms } => {
                self.matching(value, arms, tail, span)?
            }
            syntax::StatementKind::Return(value) => (self.returning(value)?, true),
            syntax::StatementKind::Evaluate(syntax::Expression {
                kind: syntax::ExpressionKind::Call(name, arguments),
                ..
            }) if name == "print" => {
                let [argument] = arguments.as_slice() else {
                    return Err(Diagnostic::new(span, "`print` takes exactly one argument"));
                };
                let value = self.expression(argument, None)?;
                if !matches!(value.ty, Type::Scalar(_)) {
                    return Err(Diagnostic::new(
                        span,
                        "`print` supports only integer and bool values",
                    ));
                }
                (
                    ir::Statement::Print {
                        value,
                        newline: true,
                    },
                    false,
                )
            }
            syntax::StatementKind::Evaluate(value) => {
                let value = self.expression(value, None)?;
                if self.destructor_of(&value.ty).is_some() {
                    return Err(Diagnostic::new(
                        span,
                        "discarding a value with a destructor is not supported; bind it with `let`",
                    ));
                }
                if matches!(value.ty, Type::Array(_, _)) {
                    return Err(Diagnostic::new(
                        span,
                        "array values are only supported in initialized bindings",
                    ));
                }
                (ir::Statement::Evaluate(value), false)
            }
            syntax::StatementKind::If {
                condition,
                then_block,
                else_block,
            } => {
                let condition = self.expression(condition, Some(&Type::Scalar(Scalar::Bool)))?;
                let before = self.moved.clone();
                let then_block = self.block(then_block, tail)?;
                let after_then = std::mem::replace(&mut self.moved, before);
                let else_block = self.block(else_block, tail)?;
                self.merge(after_then, then_block.returns, else_block.returns);
                let returns = then_block.returns && else_block.returns;
                (
                    ir::Statement::If {
                        condition,
                        then_block,
                        else_block,
                    },
                    returns,
                )
            }
            syntax::StatementKind::For {
                name,
                start,
                end,
                body,
            } => {
                let ty = Type::Scalar(Scalar::Usize);
                let start = self.expression(start, Some(&ty))?;
                let end = self.expression(end, Some(&ty))?;
                self.scopes.push(HashMap::new());
                let index = self.bind(name, ty, false, span)?;
                self.loops.push(false);
                self.loop_scopes.push(self.scopes.len());
                let body = self.block(body, false)?;
                self.loop_scopes.pop();
                self.loops.pop();
                self.scopes.pop();
                (
                    ir::Statement::For {
                        index,
                        start,
                        end,
                        body,
                        span,
                    },
                    false,
                )
            }
            syntax::StatementKind::While { condition, body } => {
                let condition = self.expression(condition, Some(&Type::Scalar(Scalar::Bool)))?;
                self.loops.push(false);
                self.loop_scopes.push(self.scopes.len());
                let body = self.block(body, false)?;
                self.loop_scopes.pop();
                self.loops.pop();
                (
                    ir::Statement::While {
                        condition,
                        body,
                        span,
                    },
                    false,
                )
            }
            syntax::StatementKind::Loop(body) => {
                self.loops.push(false);
                self.loop_scopes.push(self.scopes.len());
                let body = self.block(body, false)?;
                self.loop_scopes.pop();
                let breaks = self.loops.pop().unwrap();
                (ir::Statement::Loop { body, breaks, span }, !breaks)
            }
            syntax::StatementKind::Break => {
                let Some(breaks) = self.loops.last_mut() else {
                    return Err(Diagnostic::new(span, "`break` outside of a loop"));
                };
                *breaks = true;
                (self.leave_loop(ir::Statement::Break), true)
            }
            syntax::StatementKind::Continue => {
                if self.loops.is_empty() {
                    return Err(Diagnostic::new(span, "`continue` outside of a loop"));
                }
                (self.leave_loop(ir::Statement::Continue), true)
            }
            syntax::StatementKind::Block(statements) => {
                let block = self.block(statements, tail)?;
                let returns = block.returns;
                (ir::Statement::Block(block), returns)
            }
        })
    }

    fn hint(&self, expression: &syntax::Expression) -> Result<Option<Type>, Diagnostic> {
        use syntax::ExpressionKind as Ast;
        Ok(match &expression.kind {
            Ast::Number(raw) => number(raw, expression.span)?.1.map(Type::Scalar),
            Ast::Boolean(_) => Some(Type::Scalar(Scalar::Bool)),
            Ast::Unit => Some(Type::Unit),
            Ast::Name(name) => Some(self.locals[self.lookup(name, expression.span)?].ty.clone()),
            Ast::Negate(value) => self.hint(value)?,
            Ast::Not(_) => Some(Type::Scalar(Scalar::Bool)),
            Ast::Binary(operation, left, right) if operation.arithmetic() => {
                self.hint(left)?.or(self.hint(right)?)
            }
            Ast::Binary(_, _, _) => Some(Type::Scalar(Scalar::Bool)),
            Ast::Call(name, _) => {
                if name == "Ok" || name == "Err" {
                    return Ok(None);
                }
                let index = self.names.get(name).ok_or_else(|| {
                    Diagnostic::new(expression.span, format!("unknown function `{name}`"))
                })?;
                let result = &self.signatures[*index].result;
                if self.signatures[*index].generics.is_empty() {
                    Some(result.clone())
                } else {
                    None
                }
            }
            Ast::Path(name, _, _) => Some(self.enumeration(name, expression.span)?),
            Ast::Try(value) => match self.hint(value)? {
                Some(ty) if ty.is_result() => Some(ok_type(&ty)),
                _ => None,
            },
            Ast::Length(_) => Some(Type::Scalar(Scalar::Usize)),
            Ast::Index(base, _) => match self.hint(base)? {
                Some(Type::Array(element, _) | Type::Slice(element, _)) => {
                    Some(Type::Scalar(element))
                }
                _ => None,
            },
            Ast::Borrow(base, exclusive) => match self.hint(base)? {
                Some(Type::Array(element, _)) => Some(Type::Slice(element, *exclusive)),
                _ => None,
            },
            Ast::Array(_) => None,
            Ast::Construct(name, _) => Some(resolve(
                &Type::Struct {
                    name: name.clone(),
                    fields: Vec::new(),
                },
                self.structs,
                self.enums,
                expression.span,
            )?),
            Ast::Field(base, field) => match self.hint(base)? {
                Some(ty @ Type::Struct { .. }) => {
                    Some(Type::Scalar(self.field(&ty, field, expression.span)?.1))
                }
                _ => None,
            },
        })
    }

    fn field(&self, ty: &Type, field: &str, span: Span) -> Result<(usize, Scalar), Diagnostic> {
        let Type::Struct { name, .. } = ty else {
            return Err(Diagnostic::new(span, format!("{ty} has no fields")));
        };
        let definition = self
            .structs
            .iter()
            .find(|definition| definition.name == *name)
            .unwrap();
        definition
            .fields
            .iter()
            .position(|(other, _)| other == field)
            .map(|index| (index, definition.fields[index].1))
            .ok_or_else(|| Diagnostic::new(span, format!("`{name}` has no field `{field}`")))
    }

    fn enumeration(&self, name: &str, span: Span) -> Result<Type, Diagnostic> {
        self.enums
            .iter()
            .find(|other| other.to_string() == name)
            .cloned()
            .ok_or_else(|| Diagnostic::new(span, format!("unknown enum `{name}`")))
    }

    fn variant(
        &mut self,
        ty: Type,
        variant: usize,
        values: &[syntax::Expression],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let Type::Enum { variants, .. } = &ty else {
            unreachable!()
        };
        let (name, fields) = &variants[variant];
        let values = match values {
            [
                syntax::Expression {
                    kind: syntax::ExpressionKind::Unit,
                    ..
                },
            ] if fields.is_empty() => &[],
            _ => values,
        };
        if fields.len() != values.len() {
            return Err(Diagnostic::new(
                span,
                format!("variant `{name}` takes {} value(s)", fields.len()),
            ));
        }
        let values = values
            .iter()
            .zip(fields.clone())
            .map(|(value, scalar)| self.expression(value, Some(&Type::Scalar(scalar))))
            .collect::<Result<_, _>>()?;
        Ok(Expression {
            ty,
            kind: ExpressionKind::Variant { variant, values },
            span,
        })
    }

    fn matching(
        &mut self,
        value: &syntax::Expression,
        arms: &[(syntax::Pattern, Vec<syntax::Statement>, Span)],
        tail: bool,
        span: Span,
    ) -> Result<(ir::Statement, bool), Diagnostic> {
        let value = self.expression(value, None)?;
        let Type::Enum { name, variants } = value.ty.clone() else {
            return Err(Diagnostic::new(
                span,
                "`match` currently requires an enum or `Result`",
            ));
        };
        let mut covered = vec![false; variants.len()];
        let mut wildcard = false;
        let mut output = Vec::new();
        let mut returns = true;
        let before = self.moved.clone();
        let mut joined: Option<(Vec<bool>, bool)> = None;
        for (pattern, body, arm_span) in arms {
            if wildcard || covered.iter().all(|seen| *seen) {
                return Err(Diagnostic::new(*arm_span, "unreachable match arm"));
            }
            self.scopes.push(HashMap::new());
            let (variant, bindings) = match pattern {
                syntax::Pattern::Wildcard => {
                    wildcard = true;
                    (None, Vec::new())
                }
                syntax::Pattern::Variant {
                    enumeration,
                    variant,
                    bindings,
                } => {
                    if enumeration.is_none() != value.ty.is_result()
                        || enumeration.as_ref().is_some_and(|other| *other != name)
                    {
                        return Err(Diagnostic::new(
                            *arm_span,
                            format!("pattern does not match type {name}"),
                        ));
                    }
                    let index = variants
                        .iter()
                        .position(|(other, _)| other == variant)
                        .ok_or_else(|| {
                            Diagnostic::new(
                                *arm_span,
                                format!("`{name}` has no variant `{variant}`"),
                            )
                        })?;
                    if covered[index] {
                        return Err(Diagnostic::new(*arm_span, "unreachable match arm"));
                    }
                    covered[index] = true;
                    let fields = variants[index].1.clone();
                    if bindings.len() != fields.len() {
                        return Err(Diagnostic::new(
                            *arm_span,
                            format!("variant `{variant}` has {} field(s)", fields.len()),
                        ));
                    }
                    let mut locals = Vec::new();
                    for (binding, scalar) in bindings.iter().zip(fields) {
                        locals.push(if binding == "_" {
                            None
                        } else {
                            Some(self.bind(binding, Type::Scalar(scalar), false, *arm_span)?)
                        });
                    }
                    (Some(index), locals)
                }
            };
            let mut body = self.block(body, tail)?;
            let after = std::mem::replace(&mut self.moved, before.clone());
            joined = Some(match joined {
                None => (after, body.returns),
                Some((previous, previous_returns)) => {
                    self.moved = previous;
                    self.merge(after, body.returns, previous_returns);
                    let merged = std::mem::replace(&mut self.moved, before.clone());
                    (merged, previous_returns && body.returns)
                }
            });
            let scope = self.scopes.pop().unwrap();
            body.locals.extend(scope.into_values());
            body.locals.sort_unstable();
            returns &= body.returns;
            output.push(ir::Arm {
                variant,
                bindings,
                body,
            });
        }
        if let Some((moved, _)) = joined {
            self.moved = moved;
        }
        if !wildcard && !covered.iter().all(|seen| *seen) {
            let missing = variants
                .iter()
                .zip(&covered)
                .filter(|(_, seen)| !**seen)
                .map(|((variant, _), _)| variant.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Diagnostic::new(
                span,
                format!("non-exhaustive match; missing {missing}"),
            ));
        }
        Ok((
            ir::Statement::Match {
                value,
                arms: output,
            },
            returns,
        ))
    }

    fn literal(
        &self,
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

    fn as_slice(&self, value: Expression) -> Result<Expression, Diagnostic> {
        match value.ty {
            Type::Slice(..) => Ok(value),
            Type::Array(element, _) => {
                let ExpressionKind::Local(local) = value.kind else {
                    return Err(Diagnostic::new(
                        value.span,
                        "only named arrays can be borrowed or indexed",
                    ));
                };
                Ok(Expression {
                    ty: Type::Slice(element, false),
                    kind: ExpressionKind::SharedSlice(local),
                    span: value.span,
                })
            }
            _ => Err(Diagnostic::new(
                value.span,
                "expected an array or shared slice",
            )),
        }
    }

    fn expression(
        &mut self,
        source: &syntax::Expression,
        expected: Option<&Type>,
    ) -> Result<Expression, Diagnostic> {
        use syntax::ExpressionKind as Ast;
        let span = source.span;
        let expression = match &source.kind {
            Ast::Number(raw) => self.literal(raw, false, expected, span)?,
            Ast::Boolean(value) => Expression {
                ty: Type::Scalar(Scalar::Bool),
                kind: ExpressionKind::Boolean(*value),
                span,
            },
            Ast::Unit => Expression {
                ty: Type::Unit,
                kind: ExpressionKind::Unit,
                span,
            },
            Ast::Name(name) => {
                let local = self.lookup(name, span)?;
                if self.locals[local].drop.is_some() || self.destructor_self == Some(local) {
                    if self.destructor_self == Some(local) {
                        return Err(Diagnostic::new(
                            span,
                            "`self` cannot be moved out of a destructor",
                        ));
                    }
                    if self.moved[local] {
                        return Err(Diagnostic::new(
                            span,
                            format!("use of moved value `{name}`"),
                        ));
                    }
                    if self.loops.len() > self.depths[local] {
                        return Err(Diagnostic::new(
                            span,
                            format!("value `{name}` would be moved in every loop iteration"),
                        ));
                    }
                    self.moved[local] = true;
                    self.pending_moves = true;
                    return Ok(Expression {
                        ty: self.locals[local].ty.clone(),
                        kind: ExpressionKind::Move(local),
                        span,
                    });
                }
                if let Type::Param { copy: false, .. } = self.locals[local].ty {
                    if self.moved[local] {
                        return Err(Diagnostic::new(
                            span,
                            format!(
                                "use of moved value `{name}`; constrain the type parameter with `Copy` to duplicate it"
                            ),
                        ));
                    }
                    if self.loops.len() > self.depths[local] {
                        return Err(Diagnostic::new(
                            span,
                            format!("value `{name}` would be moved in every loop iteration"),
                        ));
                    }
                    self.moved[local] = true;
                }
                Expression {
                    ty: self.locals[local].ty.clone(),
                    kind: ExpressionKind::Local(local),
                    span,
                }
            }
            Ast::Array(elements) => {
                let Some(Type::Array(element, length)) = expected else {
                    return Err(Diagnostic::new(
                        span,
                        "array literals require an explicit array type",
                    ));
                };
                if elements.len() != *length {
                    return Err(Diagnostic::new(
                        span,
                        "array literal length does not match its type",
                    ));
                }
                let values = elements
                    .iter()
                    .map(|value| self.expression(value, Some(&Type::Scalar(*element))))
                    .collect::<Result<_, _>>()?;
                Expression {
                    ty: Type::Array(*element, *length),
                    kind: ExpressionKind::Array(values),
                    span,
                }
            }
            Ast::Borrow(base, exclusive) => {
                let Ast::Name(name) = &base.kind else {
                    return Err(Diagnostic::new(
                        span,
                        "borrowing currently requires a named array",
                    ));
                };
                let local = self.lookup(name, span)?;
                let Type::Array(element, _) = self.locals[local].ty else {
                    return Err(Diagnostic::new(
                        span,
                        "only local arrays can be borrowed; slices pass directly",
                    ));
                };
                if *exclusive && !self.locals[local].mutable {
                    return Err(Diagnostic::new(
                        span,
                        format!("cannot borrow immutable `{name}` as `&mut`; declare it `let mut`"),
                    ));
                }
                Expression {
                    ty: Type::Slice(element, *exclusive),
                    kind: if *exclusive {
                        ExpressionKind::MutableSlice(local)
                    } else {
                        ExpressionKind::SharedSlice(local)
                    },
                    span,
                }
            }
            Ast::Length(base) => {
                let value = self.expression(base, None)?;
                let slice = self.as_slice(value)?;
                Expression {
                    ty: Type::Scalar(Scalar::Usize),
                    kind: ExpressionKind::Length(Box::new(slice)),
                    span,
                }
            }
            Ast::Construct(name, fields) => {
                let ty = resolve(
                    &Type::Struct {
                        name: name.clone(),
                        fields: Vec::new(),
                    },
                    self.structs,
                    self.enums,
                    span,
                )?;
                let definition = self
                    .structs
                    .iter()
                    .find(|definition| definition.name == *name)
                    .ok_or_else(|| Diagnostic::new(span, format!("`{name}` is not a struct")))?;
                if fields.len() != definition.fields.len()
                    || fields
                        .iter()
                        .zip(&definition.fields)
                        .any(|((given, _, _), (declared, _))| given != declared)
                {
                    let order = definition
                        .fields
                        .iter()
                        .map(|(field, _)| field.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(Diagnostic::new(
                        span,
                        format!(
                            "`{name}` requires every field once, in declaration order: {order}"
                        ),
                    ));
                }
                let scalars = definition
                    .fields
                    .iter()
                    .map(|(_, scalar)| Type::Scalar(*scalar))
                    .collect::<Vec<_>>();
                let values = fields
                    .iter()
                    .zip(&scalars)
                    .map(|((_, value, _), ty)| self.expression(value, Some(ty)))
                    .collect::<Result<Vec<_>, _>>()?;
                Expression {
                    ty,
                    kind: ExpressionKind::Construct(values),
                    span,
                }
            }
            Ast::Field(base, field) => {
                let base = match &base.kind {
                    Ast::Name(name) => {
                        let local = self.lookup(name, base.span)?;
                        if self.moved[local] {
                            return Err(Diagnostic::new(
                                base.span,
                                format!("use of moved value `{name}`"),
                            ));
                        }
                        Expression {
                            ty: self.locals[local].ty.clone(),
                            kind: ExpressionKind::Local(local),
                            span: base.span,
                        }
                    }
                    _ => {
                        let base = self.expression(base, None)?;
                        if self.destructor_of(&base.ty).is_some() {
                            return Err(Diagnostic::new(
                                span,
                                "reading a field of a temporary with a destructor is not supported; bind it first",
                            ));
                        }
                        base
                    }
                };
                let (index, scalar) = self.field(&base.ty, field, span)?;
                Expression {
                    ty: Type::Scalar(scalar),
                    kind: ExpressionKind::Field {
                        base: Box::new(base),
                        field: index,
                    },
                    span,
                }
            }
            Ast::Index(base, index) => {
                let value = self.expression(base, None)?;
                let slice = self.as_slice(value)?;
                let Type::Slice(element, _) = slice.ty else {
                    unreachable!()
                };
                let index = self.expression(index, Some(&Type::Scalar(Scalar::Usize)))?;
                Expression {
                    ty: Type::Scalar(element),
                    kind: ExpressionKind::IndexChecked {
                        slice: Box::new(slice),
                        index: Box::new(index),
                    },
                    span,
                }
            }
            Ast::Path(name, variant, values) => {
                let ty = self.enumeration(name, span)?;
                let Type::Enum { variants, .. } = &ty else {
                    unreachable!()
                };
                let index = variants
                    .iter()
                    .position(|(other, _)| other == variant)
                    .ok_or_else(|| {
                        Diagnostic::new(span, format!("`{name}` has no variant `{variant}`"))
                    })?;
                self.variant(ty, index, values, span)?
            }
            Ast::Try(value) => {
                let value = self.expression(value, None)?;
                if self.pending_moves {
                    return Err(Diagnostic::new(
                        span,
                        "`?` after moving a value with a destructor in the same statement is not supported; bind the fallible value first",
                    ));
                }
                if !value.ty.is_result() {
                    return Err(Diagnostic::new(span, "`?` requires a `Result` value"));
                }
                if !self.result.is_result() || error_type(&self.result) != error_type(&value.ty) {
                    return Err(Diagnostic::new(
                        span,
                        "`?` requires the function to return a `Result` with the same error type",
                    ));
                }
                Expression {
                    ty: ok_type(&value.ty),
                    kind: ExpressionKind::Try(Box::new(value), self.live(0)),
                    span,
                }
            }
            Ast::Negate(value) => {
                if let Ast::Number(raw) = &value.kind {
                    self.literal(raw, true, expected, span)?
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
            Ast::Not(value) => {
                let value = self.expression(value, Some(&Type::Scalar(Scalar::Bool)))?;
                Expression {
                    ty: Type::Scalar(Scalar::Bool),
                    kind: ExpressionKind::Not(Box::new(value)),
                    span,
                }
            }
            Ast::Binary(operation, left, right) => {
                let operand_type = if operation.logical() {
                    Type::Scalar(Scalar::Bool)
                } else {
                    let hint = self.hint(left)?.or(self.hint(right)?);
                    hint.or_else(|| {
                        operation
                            .arithmetic()
                            .then_some(expected.cloned())
                            .flatten()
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
                if scalar == Scalar::Bool
                    && !matches!(
                        operation,
                        Binary::Equal | Binary::NotEqual | Binary::And | Binary::Or
                    )
                {
                    return Err(Diagnostic::new(
                        span,
                        "this operator requires integer operands",
                    ));
                }
                let left = Box::new(self.expression(left, Some(&operand_type))?);
                let right = Box::new(self.expression(right, Some(&operand_type))?);
                let (ty, kind) = if operation.arithmetic() {
                    (
                        operand_type,
                        ExpressionKind::CheckedBinary {
                            operation: *operation,
                            left,
                            right,
                        },
                    )
                } else if operation.logical() {
                    (
                        Type::Scalar(Scalar::Bool),
                        ExpressionKind::Logical {
                            operation: *operation,
                            left,
                            right,
                        },
                    )
                } else {
                    (
                        Type::Scalar(Scalar::Bool),
                        ExpressionKind::Compare {
                            operation: *operation,
                            left,
                            right,
                        },
                    )
                };
                Expression { ty, kind, span }
            }
            Ast::Call(name, arguments) => {
                if name == "Ok" || name == "Err" {
                    let ty = expected.filter(|ty| ty.is_result()).cloned().ok_or_else(|| {
                        Diagnostic::new(
                            span,
                            format!("`{name}` needs a `Result` type from context (annotation or return type)"),
                        )
                    })?;
                    return self.variant(ty, if name == "Ok" { 0 } else { 1 }, arguments, span);
                }
                if self.lookup(name, span).is_ok() {
                    return Err(Diagnostic::new(
                        span,
                        "calling a local value is not supported",
                    ));
                }
                let function = *self
                    .names
                    .get(name)
                    .ok_or_else(|| Diagnostic::new(span, format!("unknown function `{name}`")))?;
                let signature = &self.signatures[function];
                let parameters = signature.parameters.clone();
                if parameters.len() != arguments.len() {
                    return Err(Diagnostic::new(
                        span,
                        format!("wrong number of arguments to `{name}`"),
                    ));
                }
                let generics = signature.generics.clone();
                let mut bound: Vec<Option<Type>> = vec![None; generics.len()];
                let mut checked_arguments = Vec::new();
                for (argument, ty) in arguments.iter().zip(parameters.iter()) {
                    let position = match ty {
                        Type::Param { name, .. } => {
                            generics.iter().position(|(other, _)| other == name)
                        }
                        _ => None,
                    };
                    let expected = match position {
                        Some(position) => bound[position].clone(),
                        None => Some(ty.clone()),
                    };
                    let value = self.expression(argument, expected.as_ref())?;
                    if let Some(position) = position {
                        if matches!(value.ty, Type::Unit | Type::Array(..) | Type::Slice(..)) {
                            return Err(Diagnostic::new(
                                argument.span,
                                "type parameters currently accept only scalars, structs, enums and other type parameters",
                            ));
                        }
                        if generics[position].1
                            && let Type::Param { copy: false, name } = &value.ty
                        {
                            return Err(Diagnostic::new(
                                argument.span,
                                format!(
                                    "`{name}` must be constrained by `Copy` to satisfy this call"
                                ),
                            ));
                        }
                        if generics[position].1 && self.destructor_of(&value.ty).is_some() {
                            return Err(Diagnostic::new(
                                argument.span,
                                format!("`{}` implements `Drop` and is not `Copy`", value.ty),
                            ));
                        }
                        bound[position] = Some(value.ty.clone());
                    }
                    checked_arguments.push(value);
                }
                let arguments = checked_arguments;
                let types = bound
                    .into_iter()
                    .map(|ty| {
                        ty.ok_or_else(|| {
                            Diagnostic::new(
                                span,
                                format!("cannot infer every type parameter of `{name}` from its arguments"),
                            )
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let bindings: Vec<(String, Type)> = generics
                    .iter()
                    .map(|(name, _)| name.clone())
                    .zip(types.iter().cloned())
                    .collect();
                let result = instantiate(&self.signatures[function].result, &bindings);
                let abstract_call =
                    self.generic || types.iter().any(|ty| matches!(ty, Type::Param { .. }));
                let function = if abstract_call {
                    function
                } else {
                    let mut instances = self.instances.borrow_mut();
                    match instances
                        .iter()
                        .position(|(index, other)| *index == function && *other == types)
                    {
                        Some(existing) => existing,
                        None => {
                            if instances.len() >= INSTANCE_LIMIT {
                                return Err(Diagnostic::new(
                                    span,
                                    format!("more than {INSTANCE_LIMIT} function instances"),
                                ));
                            }
                            instances.push((function, types));
                            instances.len() - 1
                        }
                    }
                };
                let mut uses = Vec::new();
                arguments
                    .iter()
                    .for_each(|argument| self.uses(argument, &mut uses));
                for &(root, exclusive) in &uses {
                    if exclusive && uses.iter().filter(|(other, _)| *other == root).count() > 1 {
                        return Err(Diagnostic::new(
                            span,
                            format!(
                                "`{}` is mutably borrowed and used again in the same call",
                                self.locals[root].name
                            ),
                        ));
                    }
                }
                self.calls.push(function);
                Expression {
                    ty: result,
                    kind: ExpressionKind::Call {
                        function,
                        arguments,
                    },
                    span,
                }
            }
        };
        if let Some(expected) = expected
            && expression.ty != *expected
        {
            return Err(Diagnostic::new(
                span,
                format!("expected {expected}, found {}", expression.ty),
            ));
        }
        Ok(expression)
    }
}

fn ok_type(result: &Type) -> Type {
    let Type::Enum { variants, .. } = result else {
        unreachable!()
    };
    variants[0]
        .1
        .first()
        .map_or(Type::Unit, |scalar| Type::Scalar(*scalar))
}

fn error_type(result: &Type) -> Vec<Scalar> {
    let Type::Enum { variants, .. } = result else {
        unreachable!()
    };
    variants[1].1.clone()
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
