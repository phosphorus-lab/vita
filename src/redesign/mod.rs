mod c_buffer;
mod classes;
mod closures;
mod dimensions;
mod enums;
mod hover;
pub use hover::HoverInfo;
mod liveness;
mod primitives;
pub(crate) use primitives::OCTET_INTRINSICS;
mod records;
mod returns;
mod scalars;
mod storage;
mod sync;
mod threads;
mod time;
mod type_patterns;
mod variadic_call;
mod variadics;

use crate::diagnostic::{Diagnostic, Span};
use crate::ir::{self, Binary, Expression, ExpressionKind as IrExpr, Scalar, Statement, Type};
use std::collections::{BTreeMap, HashMap};
use vita_parser::ast::{
    self, AssignOp, BinaryOp, Expr, ExprKind, Item, Literal, LoopHeader, Stmt, UnaryOp,
};

const I32: Scalar = Scalar::Integer {
    bits: 32,
    signed: true,
};

pub fn check(source: &str) -> Result<ir::Program, Diagnostic> {
    crate::redesign_prepare::compile_inline(source)
}

pub(crate) fn lower(program: ast::Program, source: &str) -> Result<ir::Program, Diagnostic> {
    lower_inner(program, source, None, None)
}

pub(crate) fn lower_with_keys(
    program: ast::Program,
    source: &str,
    keys: &mut Vec<String>,
) -> Result<ir::Program, Diagnostic> {
    lower_inner(program, source, None, Some(keys))
}

pub(crate) fn lower_with_hovers(
    program: ast::Program,
    source: &str,
    hovers: &mut Vec<HoverInfo>,
    calls: &mut Vec<(ast::Span, usize)>,
) -> Result<ir::Program, Diagnostic> {
    let mut collector = hover::Collector::default();
    let result = lower_inner(program, source, Some(&mut collector), None);
    calls.append(&mut collector.calls);
    collector.append(hovers);
    result
}

fn lower_inner(
    program: ast::Program,
    source: &str,
    hovers: Option<&mut hover::Collector>,
    keys: Option<&mut Vec<String>>,
) -> Result<ir::Program, Diagnostic> {
    let mut program = crate::redesign_prepare::prepare(program)?;
    let locations = SourceLocations::from(source);
    let classes = classes::Classes::collect(&mut program.items, &locations)?;
    let enums = enums::EnumDefinitions::collect(&program.items)?;
    let records = records::Records::collect(&mut program.items, &enums)?;
    enums.validate(&records)?;
    classes.validate_types(&records, &enums, &locations)?;
    let mut functions = Vec::new();
    let mut names = HashMap::new();
    for item in &program.items {
        if matches!(item, Item::Enum { .. } | Item::Struct { .. }) {
            continue;
        }
        let Item::Function(function) = item else {
            return Err(Diagnostic::new(
                origin(),
                "this declaration is not implemented in redesign lowering",
            ));
        };
        if function.name == "print"
            || names
                .insert(function.name.clone(), functions.len())
                .is_some()
        {
            return Err(Diagnostic::new(
                origin(),
                format!("duplicate or reserved function `{}`", function.name),
            ));
        }
        functions.push(function.clone());
    }
    let has_body = !program.body.statements.is_empty() || program.body.tail.is_some();
    let entry = if let Some(entry) = names.get("main") {
        if has_body {
            return Err(Diagnostic::new(
                origin(),
                "top-level statements cannot accompany an explicit main",
            ));
        }
        *entry
    } else if has_body {
        let entry = functions.len();
        functions.push(ast::Function {
            source: None,
            bounds: vec![],
            public: false,
            name: "main".into(),
            generics: Vec::new(),
            params: Vec::new(),
            return_type: None,
            body: std::mem::replace(
                &mut program.body,
                ast::Block {
                    statements: Vec::new(),
                    tail: None,
                },
            ),
        });
        entry
    } else {
        return Err(Diagnostic::new(
            origin(),
            "missing `fn main` or top-level code",
        ));
    };
    if !functions[entry].params.is_empty() {
        return Err(Diagnostic::new(origin(), "main must not have parameters"));
    }
    if !functions[entry].generics.is_empty() {
        return Err(Diagnostic::new(origin(), "main must not be generic"));
    }
    let mut compiler = Compiler {
        functions: &functions,
        classes,
        enums,
        records,
        names,
        instances: Vec::new(),
        active_calls: Vec::new(),
        return_probe: None,
        workers: Vec::new(),
        stack: crate::stack_budget::StackBudget::current(),
        entry,
        locations,
        hovers: hovers.map(|collector| (source, collector)),
    };
    let entry = compiler.ensure(entry, Vec::new(), HashMap::new(), None, origin())?;
    if matches!(
        compiler.instances[entry].result,
        Some(Type::Scalar(Scalar::Octets) | Type::Cell(Scalar::Octets))
    ) {
        return Err(Diagnostic::new(
            origin(),
            "main cannot return private binary storage",
        ));
    }
    for (index, function) in functions.iter().enumerate() {
        if !function.generics.is_empty()
            || !compiler
                .classes
                .implementation_methods
                .contains_key(&function.name)
                && function.name.starts_with("#")
                && function
                    .params
                    .first()
                    .is_some_and(|param| param.name == records::RECEIVER)
            || function
                .params
                .iter()
                .any(|param| param.ty.is_none() || param.variadic.is_some())
        {
            continue;
        }
        let parameters = function
            .params
            .iter()
            .map(|param| {
                let span = param
                    .name_span
                    .map_or_else(origin, |span| compiler.locations.span(span.start));
                compiler.binding_annotation(param.ty.as_ref().unwrap(), &HashMap::new(), span)
            })
            .collect::<Result<_, _>>()?;
        compiler.ensure(index, parameters, HashMap::new(), None, origin())?;
    }
    compiler.check_recursive_signatures()?;
    compiler.check_workers()?;
    if let Some(keys) = keys {
        keys.extend(compiler.instances.iter().map(|instance| {
            let declaration = &instance.body.as_ref().expect("checked function body").name;
            let generics: BTreeMap<_, _> = instance.generics.iter().collect();
            let mut key = format!("{declaration}|{:?}|{generics:?}", instance.parameters);
            if instance.synthetic
                && let Some(Type::CellEnum { variants, .. }) = &instance.result
            {
                // A caller may exit while evaluating the remaining arguments. In
                // that case only a prefix is known, and its mapper result ABI
                // can depend on the caller's expected type.
                key.push_str(&format!("|{variants:?}"));
            }
            key
        }));
    }
    let functions = compiler
        .instances
        .into_iter()
        .map(|instance| {
            let mut function = instance.body.expect("all instances were checked");
            liveness::prune(&mut function);
            function
        })
        .collect();
    Ok(ir::Program {
        source_files: Vec::new(),
        structs: Vec::new(),
        functions,
        entry,
    })
}

const MAX_CALL_DEPTH: usize = 20;
const MAX_LOWERING_DEPTH: usize = 32;

struct Instance {
    synthetic: bool,
    mapper_ordinal: Option<usize>,
    mappers: Vec<variadics::Mapper>,
    pending_mappers: Vec<variadics::MapperDraft>,
    worker_effect: Option<String>,
    call_depth: usize,
    callees: Vec<(usize, Span)>,
    declaration: usize,
    parameters: Vec<Type>,
    generics: HashMap<String, Type>,
    result: Option<Type>,
    call_context: Option<Type>,
    body: Option<ir::Function>,
}

struct Compiler<'a> {
    functions: &'a [ast::Function],
    enums: enums::EnumDefinitions,
    records: records::Records,
    classes: classes::Classes,
    names: HashMap<String, usize>,
    instances: Vec<Instance>,
    active_calls: Vec<usize>,
    return_probe: Option<returns::Probe>,
    workers: Vec<(usize, Span)>,
    stack: crate::stack_budget::StackBudget,
    entry: usize,
    locations: SourceLocations,
    hovers: Option<(&'a str, &'a mut hover::Collector)>,
}

impl Compiler<'_> {
    fn check_instance_budget(&self, span: Span) -> Result<(), Diagnostic> {
        // Each source function may need a checked body even when its module
        // is only imported. Keep a separate allowance for specializations.
        if self.instances.len() >= self.functions.len().saturating_add(256) {
            return Err(Diagnostic::new(span, "function instance limit exceeded"));
        }
        Ok(())
    }

    fn hover(&mut self, span: ast::Span, name: &str, ty: &Type) {
        if self.return_probe.is_none()
            && let Some((source, hovers)) = &mut self.hovers
        {
            hovers.record(source, span, name, ty);
        }
    }

    fn annotation(
        &self,
        ty: &ast::Type,
        generics: &HashMap<String, Type>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let layout = self
            .enums
            .resolve(&self.records, ty, generics, &mut Vec::new(), span)?;
        Ok(self.records.expand_edge(&layout).unwrap_or(layout))
    }

    fn ensure(
        &mut self,
        declaration: usize,
        parameters: Vec<Type>,
        generics: HashMap<String, Type>,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<usize, Diagnostic> {
        let function = &self.functions[declaration];
        self.classes.check_bounds(function, &generics, span)?;
        // A recursive edge calls the existing instance with its resolved ABI.
        // Check active declarations first, even if another specialization is cached.
        if let Some(&index) = self.active_calls.iter().find(|&&index| {
            let instance = &self.instances[index];
            !instance.synthetic && instance.declaration == declaration
        }) {
            let active = &self.instances[index];
            check_recursive_call(
                function,
                active.parameters == parameters && active.generics == generics,
                span,
            )?;
            if active.result.is_none() {
                let ty = self.infer_result(index, false).or_else(|| self.infer_result(index, true))
                    .or_else(|| expected.cloned())
                    .or_else(|| self.instances[index].call_context.clone())
                    .ok_or_else(|| Diagnostic::new(span, format!(
                        "cannot infer the return type of recursive function `{}`; add a return type", function.name
                    )))?;
                self.instances[index].result = Some(return_abi(ty, false));
            }
            self.activate_mappers(index)?;
            return Ok(index);
        }
        if let Some(index) = self.instances.iter().position(|instance| {
            !instance.synthetic
                && instance.declaration == declaration
                && instance.parameters == parameters
                && instance.generics == generics
        }) {
            self.record_call(index, span)?;
            return Ok(index);
        }
        self.check_instance_budget(span)?;
        if self.active_calls.len() == MAX_CALL_DEPTH {
            return Err(Diagnostic::new(
                span,
                "function call depth exceeds the compiler limit",
            ));
        }
        let entry = declaration == self.entry;
        let result = function
            .return_type
            .as_ref()
            .map(|ty| self.binding_annotation(ty, &generics, span))
            .transpose()?;
        if entry
            && result
                .as_ref()
                .is_some_and(|ty| !matches!(ty, Type::Scalar(_) | Type::Unit))
        {
            return Err(Diagnostic::new(
                span,
                "the entry function may only return a scalar or unit",
            ));
        }
        let index = self.instances.len();
        self.instances.push(Instance {
            synthetic: false,
            mapper_ordinal: None,
            mappers: Vec::new(),
            pending_mappers: Vec::new(),
            worker_effect: None,
            call_depth: 1,
            callees: Vec::new(),
            call_context: expected.cloned(),
            declaration,
            parameters: parameters.clone(),
            generics: generics.clone(),
            result: result.clone().map(|ty| return_abi(ty, entry)),
            body: None,
        });
        self.active_calls.push(index);
        let mut checker = Checker::new(self, declaration, result, entry, generics);
        let variadics::ParameterSetup {
            locals: parameter_locals,
            prelude,
            drafts,
        } = checker.prepare_parameters(function, parameters, span)?;
        checker.prepare_recursive_mappers(index, drafts)?;
        let mut body = if prelude.returns {
            prelude
        } else {
            let mut body = checker.block(&function.body, Tail::Return)?;
            body.statements.splice(..0, prelude.statements);
            body.locals.extend(prelude.locals);
            body
        };
        if !body.returns {
            if checker
                .result
                .as_ref()
                .is_some_and(|result| *result != Type::Unit)
            {
                return Err(Diagnostic::new(span, "not every path returns a value"));
            }
            body.statements.push(Statement::Return(unit(span)));
            body.returns = true;
        }
        let result = return_abi(checker.result.clone().unwrap_or(Type::Unit), entry);
        let locals = checker.locals;
        if let Some(provisional) = &self.instances[index].result {
            require_type(Some(&source_type(provisional)), &source_type(&result), span)?;
        }
        self.instances[index].result = Some(result.clone());
        self.activate_mappers(index)?;
        self.instances[index].body = Some(ir::Function {
            name: function.name.clone(),
            parameters: parameter_locals,
            receiver: !function.name.starts_with(records::SCALAR_METHOD)
                && function
                    .params
                    .first()
                    .is_some_and(|param| param.name == records::RECEIVER),
            result,
            locals,
            body,
        });
        self.active_calls.pop();
        self.record_call(index, span)?;
        Ok(index)
    }

    // Cached calls can close a cycle without revisiting a body on the lowering
    // stack. Validate every member, independently of declaration or call order.
    fn check_recursive_signatures(&self) -> Result<(), Diagnostic> {
        for (start, instance) in self.instances.iter().enumerate() {
            if instance.synthetic {
                continue;
            }
            let mut seen = vec![false; self.instances.len()];
            let mut pending = vec![start];
            while let Some(caller) = pending.pop() {
                if std::mem::replace(&mut seen[caller], true) {
                    continue;
                }
                for &(callee, span) in &self.instances[caller].callees {
                    if !self.instances[callee].synthetic
                        && self.instances[callee].declaration == instance.declaration
                    {
                        check_recursive_call(
                            &self.functions[instance.declaration],
                            callee == start,
                            span,
                        )?;
                    }
                    pending.push(callee);
                }
            }
        }
        Ok(())
    }

    fn record_call(&mut self, callee: usize, span: Span) -> Result<(), Diagnostic> {
        let depth = self.instances[callee].call_depth;
        if self.active_calls.len() + depth > MAX_CALL_DEPTH {
            return Err(Diagnostic::new(
                span,
                "function call depth exceeds the compiler limit",
            ));
        }
        if let Some(&caller) = self.active_calls.last() {
            self.instances[caller].call_depth = self.instances[caller].call_depth.max(depth + 1);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Tail {
    Return,
    Discard,
    Deferred,
}

struct Checker<'a, 'b> {
    mapped_return: Option<Type>,
    mapper_preview: bool,
    lowering_depth: usize,
    compiler: &'a mut Compiler<'b>,
    declaration: usize,
    module: Option<usize>,
    locals: Vec<ir::Local>,
    scopes: Vec<HashMap<String, usize>>,
    binding_dimensions: HashMap<usize, Vec<(usize, usize)>>,
    result_dimensions: Vec<(usize, usize)>,
    loops: Vec<bool>,
    result: Option<Type>,
    entry: bool,
    value_loop_depths: Vec<usize>,
    generics: HashMap<String, Type>,
}

impl<'a, 'b> Checker<'a, 'b> {
    fn new(
        compiler: &'a mut Compiler<'b>,
        declaration: usize,
        result: Option<Type>,
        entry: bool,
        generics: HashMap<String, Type>,
    ) -> Self {
        Self {
            mapped_return: None,
            mapper_preview: false,
            lowering_depth: 0,
            module: compiler
                .classes
                .body_module(&compiler.functions[declaration].name),
            compiler,
            declaration,
            locals: Vec::new(),
            scopes: vec![HashMap::new()],
            binding_dimensions: HashMap::new(),
            result_dimensions: Vec::new(),
            loops: Vec::new(),
            result,
            entry,
            value_loop_depths: Vec::new(),
            generics,
        }
    }

    fn span(&self, expr: &Expr) -> Span {
        self.compiler.locations.span(expr.span.start)
    }

    fn declare(&mut self, name: &str, ty: Type, span: Span) -> Result<usize, Diagnostic> {
        if self.scopes.last().unwrap().contains_key(name) {
            return Err(Diagnostic::new(span, format!("duplicate local `{name}`")));
        }
        let local = self.temporary(ty, true, name);
        self.scopes.last_mut().unwrap().insert(name.into(), local);
        Ok(local)
    }

    fn temporary(&mut self, ty: Type, mutable: bool, name: &str) -> usize {
        let ty = self.compiler.records.expand_edge(&ty).unwrap_or(ty);
        let local = self.locals.len();
        self.locals.push(ir::Local {
            name: name.into(),
            ty,
            mutable,
            drop: None,
        });
        local
    }

    fn local(&self, local: usize, span: Span) -> Expression {
        expression(self.locals[local].ty.clone(), IrExpr::Local(local), span)
    }

    fn hover_local(&mut self, span: ast::Span, local: usize) {
        let local = &self.locals[local];
        self.compiler.hover(span, &local.name, &local.ty);
    }

    fn lookup(&self, path: &[String], span: Span) -> Result<usize, Diagnostic> {
        if let [name] = path
            && let Some(local) = self.scopes.iter().rev().find_map(|scope| scope.get(name))
        {
            return Ok(*local);
        }
        Err(Diagnostic::new(
            span,
            format!("unknown local `{}`", path.join("::")),
        ))
    }

    fn block(&mut self, block: &ast::Block, tail: Tail) -> Result<ir::Block, Diagnostic> {
        self.scopes.push(HashMap::new());
        let mut lowered = self.block_contents(block, tail)?;
        let scope = self.scopes.pop().unwrap();
        lowered.locals.extend(scope.into_values());
        lowered.locals.sort_unstable();
        Ok(lowered)
    }

    fn block_contents(&mut self, block: &ast::Block, tail: Tail) -> Result<ir::Block, Diagnostic> {
        let mut lowered = empty_block();
        for statement in &block.statements {
            if lowered.returns {
                return Err(Diagnostic::new(origin(), "unreachable statement"));
            }
            let (statement, ends) = self.statement(statement)?;
            lowered.statements.push(statement);
            lowered.returns = ends;
        }
        if let Some(value) = &block.tail
            && !matches!(tail, Tail::Deferred)
        {
            if lowered.returns {
                return Err(Diagnostic::new(self.span(value), "unreachable expression"));
            }
            match tail {
                Tail::Return => {
                    lowered.statements.push(self.return_value(Some(value))?);
                    lowered.returns = true;
                }
                Tail::Discard => {
                    let statement = self.evaluate(value)?;
                    lowered.returns = effect_terminates(&statement);
                    lowered.statements.push(statement);
                }
                Tail::Deferred => unreachable!(),
            }
        }
        Ok(lowered)
    }

    fn return_value(&mut self, value: Option<&Expr>) -> Result<Statement, Diagnostic> {
        let span = value.map_or_else(origin, |value| self.span(value));
        let mut expected = self.result.clone();
        // An early return can give a concrete type to a default-width value
        // elsewhere in the function, including another arm of the same tail.
        if expected.is_none() && self.compiler.return_probe.is_none() && value.is_some() {
            let index = *self
                .compiler
                .active_calls
                .last()
                .expect("checking a function body");
            let declaration = self.compiler.instances[index].declaration;
            let function = &self.compiler.functions[declaration];
            if self.declaration == declaration
                && (returns::has_explicit_return(&function.body)
                    || function.params.iter().any(|param| {
                        param
                            .variadic
                            .as_ref()
                            .is_some_and(|pack| pack.mapping.is_some())
                    }))
            {
                expected = self.compiler.infer_result(index, false);
            }
        }
        let value = match value {
            Some(value) => self.expr(value, expected.as_ref())?,
            None => unit(span),
        };
        if expression_terminates(&value) {
            return Ok(Statement::Evaluate(value));
        }
        let expected = self.result.clone().or(expected);
        let value = expression_type(value, expected.as_ref(), span)?;
        let value = self.check_dimensions(value, &self.result_dimensions, span);
        let actual = source_type(&value.ty);
        if self.entry && !matches!(actual, Type::Scalar(_) | Type::Unit) {
            return Err(Diagnostic::new(
                span,
                "functions currently return only scalars or unit",
            ));
        }
        self.result = expected.or(Some(actual));
        let value = if self.entry || value.ty == Type::Unit {
            read(value)
        } else {
            cell(value, false)
        };
        Ok(Statement::Return(match &self.mapped_return {
            Some(outcome) => variadics::mapping_outcome(outcome.clone(), true, value, span),
            None => value,
        }))
    }

    fn nested_lowering<T>(
        &mut self,
        span: Span,
        lower: impl FnOnce(&mut Self) -> Result<T, Diagnostic>,
    ) -> Result<T, Diagnostic> {
        if self.lowering_depth >= MAX_LOWERING_DEPTH || self.compiler.stack.exhausted() {
            return Err(Diagnostic::new(
                span,
                "lowering depth exceeds the compiler limit",
            ));
        }
        self.lowering_depth += 1;
        let result = lower(self);
        self.lowering_depth -= 1;
        result
    }

    fn statement(&mut self, statement: &Stmt) -> Result<(Statement, bool), Diagnostic> {
        self.nested_lowering(origin(), |checker| checker.statement_inner(statement))
    }

    fn statement_inner(&mut self, statement: &Stmt) -> Result<(Statement, bool), Diagnostic> {
        let lowered = match statement {
            Stmt::Bind {
                name,
                name_span,
                ty,
                value,
            } => {
                return self.bind_value(name, *name_span, ty.as_ref(), value);
            }
            Stmt::Assign { target, op, value } => self.assignment(target, *op, value)?,
            Stmt::Expr(value) => {
                let statement = self.evaluate(value)?;
                let ends = effect_terminates(&statement);
                return Ok((statement, ends));
            }
            Stmt::Return(value) => return Ok((self.return_value(value.as_ref())?, true)),
            Stmt::If { branches, fallback } => {
                let (statement, ends) = self.conditional(branches, fallback.as_ref())?;
                return Ok((statement, ends));
            }
            Stmt::Loop { header, body } => return self.loop_statement(header, body),
            Stmt::Break | Stmt::Continue => {
                if self
                    .value_loop_depths
                    .last()
                    .is_some_and(|&depth| self.loops.len() <= depth)
                {
                    return Err(Diagnostic::new(
                        origin(),
                        "loop control cannot leave a value block",
                    ));
                }
                let breaks = matches!(statement, Stmt::Break);
                let loop_breaks = self
                    .loops
                    .last_mut()
                    .ok_or_else(|| Diagnostic::new(origin(), "loop control outside a loop"))?;
                *loop_breaks |= breaks;
                return Ok((
                    if breaks {
                        Statement::Break
                    } else {
                        Statement::Continue
                    },
                    true,
                ));
            }
        };
        let ends = effect_terminates(&lowered);
        Ok((lowered, ends))
    }

    fn evaluate(&mut self, value: &Expr) -> Result<Statement, Diagnostic> {
        if let ExprKind::Block(block) = &value.kind {
            return self.block(block, Tail::Discard).map(Statement::Block);
        }
        if let ExprKind::Match { subjects, cases } = &value.kind {
            return self.match_statement(subjects, cases, self.span(value));
        }
        if let ExprKind::Call { callee, args } = &value.kind
            && let ExprKind::Name(path) = &callee.kind
            && let Some(output) = self.output_call(path, args, self.span(value))?
        {
            return Ok(output);
        }
        Ok(Statement::Evaluate(self.expr(value, None)?))
    }

    fn output_call(
        &mut self,
        path: &[String],
        args: &[Expr],
        span: Span,
    ) -> Result<Option<Statement>, Diagnostic> {
        use crate::redesign_prepare::{WRITE, WRITELN};
        let [name] = path else { return Ok(None) };
        let newline = match name.as_str() {
            WRITE => false,
            WRITELN | "print" => true,
            _ => return Ok(None),
        };
        let value = match args {
            [value] => self.scalar(value, None)?,
            [] if name == WRITELN => {
                expression(Type::Scalar(Scalar::Str), IrExpr::Text(String::new()), span)
            }
            _ => {
                return Err(Diagnostic::new(
                    span,
                    if name == WRITELN {
                        "io::writeln takes zero or one argument".into()
                    } else {
                        format!("{name} takes one argument")
                    },
                ));
            }
        };
        if value.ty.scalar() == Some(Scalar::Octets) {
            return Err(Diagnostic::new(
                span,
                "format binary data with bytes::to_hex",
            ));
        }
        self.worker_effect("console output");
        Ok(Some(Statement::Print { value, newline }))
    }

    fn read_input(
        &mut self,
        args: &[Expr],
        line: bool,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        self.worker_effect("console input");
        let function = if line { "readln" } else { "read" };
        if !args.is_empty() {
            return Err(Diagnostic::new(
                span,
                format!("`io::{function}` takes no arguments"),
            ));
        }
        let payload = if line { Scalar::Str } else { Scalar::Char };
        let scalar_type = |name: &str| ast::Type::Named {
            path: vec![name.into()],
            args: Vec::new(),
        };
        let result = ast::Type::Named {
            path: vec!["Result".into()],
            args: vec![
                scalar_type(if line { "str" } else { "char" }),
                scalar_type("str"),
            ],
        };
        let ty = self.compiler.annotation(&result, &HashMap::new(), span)?;
        if !matches!(&ty, Type::CellEnum { variants, .. } if variants.as_slice()
            == [("Ok".into(), Some(Type::Scalar(payload))),
                ("Err".into(), Some(Type::Scalar(Scalar::Str)))])
        {
            return Err(Diagnostic::new(
                span,
                format!(
                    "`io::{function}` requires `Result<{payload}, str>` with `Ok({payload}), Err(str)` variants"
                ),
            ));
        }
        Ok(expression(ty, IrExpr::ReadInput { line }, span))
    }

    fn conditional(
        &mut self,
        branches: &[(Expr, ast::Block)],
        fallback: Option<&ast::Block>,
    ) -> Result<(Statement, bool), Diagnostic> {
        self.nested_lowering(origin(), |checker| {
            checker.conditional_inner(branches, fallback)
        })
    }

    fn conditional_inner(
        &mut self,
        branches: &[(Expr, ast::Block)],
        fallback: Option<&ast::Block>,
    ) -> Result<(Statement, bool), Diagnostic> {
        let Some(((condition, yes), remaining)) = branches.split_first() else {
            unreachable!("conditional has a branch")
        };
        let condition = self.scalar(condition, Some(Scalar::Bool))?;
        if expression_terminates(&condition) {
            return Ok((Statement::Evaluate(condition), true));
        }
        let then_block = self.block(yes, Tail::Discard)?;
        let else_block = if !remaining.is_empty() {
            let (statement, returns) = self.conditional(remaining, fallback)?;
            ir::Block {
                statements: vec![statement],
                locals: Vec::new(),
                returns,
            }
        } else if let Some(fallback) = fallback {
            self.block(fallback, Tail::Discard)?
        } else {
            empty_block()
        };
        let returns = then_block.returns && else_block.returns;
        Ok((
            Statement::If {
                condition,
                then_block,
                else_block,
            },
            returns,
        ))
    }

    fn loop_statement(
        &mut self,
        header: &LoopHeader,
        body: &ast::Block,
    ) -> Result<(Statement, bool), Diagnostic> {
        self.loops.push(false);
        let statement = match header {
            LoopHeader::Always => {
                let body = self.block(body, Tail::Discard)?;
                let breaks = *self.loops.last().unwrap();
                Statement::Loop {
                    body,
                    breaks,
                    span: origin(),
                }
            }
            LoopHeader::While(condition) => {
                let span = self.span(condition);
                let condition = self.scalar(condition, Some(Scalar::Bool))?;
                if expression_terminates(&condition) {
                    self.loops.pop();
                    return Ok((Statement::Evaluate(condition), true));
                }
                let body = self.block(body, Tail::Discard)?;
                Statement::While {
                    condition,
                    body,
                    span,
                }
            }
            LoopHeader::Each {
                name,
                name_span,
                iterable,
                range_end,
            } => match range_end {
                Some((end, inclusive)) => {
                    self.each_range(name, *name_span, iterable, end, *inclusive, body)?
                }
                None => self.each(name, *name_span, iterable, body)?,
            },
        };
        let breaks = self.loops.pop().unwrap();
        let ends = effect_terminates(&statement) || matches!(header, LoopHeader::Always) && !breaks;
        Ok((statement, ends))
    }

    fn each_range(
        &mut self,
        name: &str,
        name_span: ast::Span,
        start: &Expr,
        end: &Expr,
        inclusive: bool,
        body: &ast::Block,
    ) -> Result<Statement, Diagnostic> {
        let span = self.span(start);
        let (start, end) = if unconstrained(start) && !unconstrained(end) {
            let end = self.scalar(end, None)?;
            let start = self.scalar(start, end.ty.scalar())?;
            (start, end)
        } else {
            let start = self.scalar(start, None)?;
            let end = self.scalar(end, start.ty.scalar())?;
            (start, end)
        };
        let scalar = start
            .ty
            .scalar()
            .filter(|ty| ty.integer())
            .ok_or_else(|| Diagnostic::new(span, "range endpoints must be integers"))?;
        if expression_terminates(&start) {
            return Ok(Statement::Evaluate(start));
        }
        let current = self.temporary(start.ty.clone(), true, "<range index>");
        let mut setup = vec![Statement::Initialize {
            local: current,
            value: start,
        }];
        if expression_terminates(&end) {
            setup.push(Statement::Evaluate(end));
            return Ok(Statement::Block(ir::Block {
                statements: setup,
                locals: vec![current],
                returns: true,
            }));
        }
        let limit = self.temporary(end.ty.clone(), false, "<range end>");
        setup.push(Statement::Initialize {
            local: limit,
            value: end,
        });
        let boolean = |value| expression(Type::Scalar(Scalar::Bool), IrExpr::Boolean(value), span);
        let first = self.temporary(Type::Scalar(Scalar::Bool), true, "<first range iteration>");
        setup.push(Statement::Initialize {
            local: first,
            value: boolean(true),
        });
        let compare = |operation| {
            expression(
                Type::Scalar(Scalar::Bool),
                IrExpr::Compare {
                    operation,
                    left: Box::new(self.local(current, span)),
                    right: Box::new(self.local(limit, span)),
                },
                span,
            )
        };
        let exit = Statement::If {
            condition: compare(if inclusive {
                Binary::Greater
            } else {
                Binary::GreaterEqual
            }),
            then_block: ir::Block {
                statements: vec![Statement::Break],
                locals: vec![],
                returns: false,
            },
            else_block: empty_block(),
        };
        let advance = Statement::If {
            condition: self.local(first, span),
            then_block: ir::Block {
                statements: vec![Statement::Assign {
                    local: first,
                    value: boolean(false),
                }],
                locals: vec![],
                returns: false,
            },
            else_block: ir::Block {
                statements: vec![
                    Statement::If {
                        condition: compare(Binary::GreaterEqual),
                        then_block: ir::Block {
                            statements: vec![Statement::Break],
                            locals: vec![],
                            returns: false,
                        },
                        else_block: empty_block(),
                    },
                    Statement::Assign {
                        local: current,
                        value: binary(
                            Binary::Add,
                            self.local(current, span),
                            integer(1, scalar, span),
                            scalar,
                            span,
                        ),
                    },
                ],
                locals: vec![],
                returns: false,
            },
        };
        let (_, mut body) = self.iteration_body(
            name,
            name_span,
            Type::Cell(scalar),
            self.local(current, span),
            body,
            span,
        )?;
        body.statements.splice(0..0, [advance, exit]);
        setup.push(Statement::Loop {
            body,
            breaks: true,
            span,
        });
        Ok(Statement::Block(ir::Block {
            statements: setup,
            locals: vec![current, limit, first],
            returns: false,
        }))
    }

    fn each(
        &mut self,
        name: &str,
        name_span: ast::Span,
        iterable: &Expr,
        body: &ast::Block,
    ) -> Result<Statement, Diagnostic> {
        let span = self.span(iterable);
        let iterable = self.expr(iterable, None)?;
        if expression_terminates(&iterable) {
            return Ok(Statement::Evaluate(iterable));
        }
        if matches!(
            iterable.ty,
            Type::Scalar(Scalar::Str) | Type::Cell(Scalar::Str)
        ) {
            return self.each_text(name, name_span, read(iterable), body, span);
        }
        let Type::CellArray(element, _) = &iterable.ty else {
            return Err(Diagnostic::new(
                span,
                "iteration requires an array, slice, or str",
            ));
        };
        let element = *element.clone();
        let array = self.temporary(iterable.ty.clone(), false, "<iteration array>");
        let mut setup = vec![Statement::Initialize {
            local: array,
            value: cell(iterable, false),
        }];
        let index = self.temporary(Type::Scalar(Scalar::Usize), false, "<iteration index>");
        let current = expression(
            element.clone(),
            IrExpr::CellArrayIndex {
                array: Box::new(self.local(array, span)),
                index: Box::new(self.local(index, span)),
            },
            span,
        );
        let (_, body) = self.iteration_body(name, name_span, element, current, body, span)?;
        setup.push(Statement::For {
            index,
            start: integer(0, Scalar::Usize, span),
            end: expression(
                Type::Scalar(Scalar::Usize),
                IrExpr::CellArrayLength(Box::new(self.local(array, span))),
                span,
            ),
            body,
            span,
        });
        Ok(Statement::Block(ir::Block {
            statements: setup,
            locals: vec![array],
            returns: false,
        }))
    }

    fn iteration_body(
        &mut self,
        name: &str,
        name_span: ast::Span,
        element: Type,
        current: Expression,
        body: &ast::Block,
        span: Span,
    ) -> Result<(usize, ir::Block), Diagnostic> {
        self.scopes.push(HashMap::new());
        let item = self.declare(name, element, span)?;
        self.hover_local(name_span, item);
        let mut body = self.block_contents(body, Tail::Discard)?;
        body.statements.insert(
            0,
            Statement::Initialize {
                local: item,
                value: cell(current, false),
            },
        );
        body.locals.extend(self.scopes.pop().unwrap().into_values());
        body.locals.sort_unstable();
        Ok((item, body))
    }

    fn each_text(
        &mut self,
        name: &str,
        name_span: ast::Span,
        value: Expression,
        body: &ast::Block,
        span: Span,
    ) -> Result<Statement, Diagnostic> {
        let word = Type::Scalar(Scalar::Usize);
        let text = self.temporary(Type::Scalar(Scalar::Str), false, "<iteration text>");
        let offset = self.temporary(word.clone(), true, "<iteration byte offset>");
        let length = self.temporary(word.clone(), false, "<iteration byte length>");
        let primitive = |ty, op, args| expression(ty, IrExpr::Primitive { op, args }, span);
        let current = primitive(
            Type::Scalar(Scalar::Char),
            ir::PrimitiveOp::TextCharAtByte,
            vec![self.local(text, span), self.local(offset, span)],
        );
        let (item, mut body) = self.iteration_body(
            name,
            name_span,
            Type::Cell(Scalar::Char),
            current,
            body,
            span,
        )?;
        let width = primitive(
            word.clone(),
            ir::PrimitiveOp::CharUtf8Width,
            vec![read(self.local(item, span))],
        );
        // Advance before entering user code so continue and edits to the binding
        // cannot change the next UTF-8 boundary.
        body.statements.insert(
            1,
            Statement::Assign {
                local: offset,
                value: binary(
                    Binary::Add,
                    self.local(offset, span),
                    width,
                    Scalar::Usize,
                    span,
                ),
            },
        );
        Ok(Statement::Block(ir::Block {
            statements: vec![
                Statement::Initialize { local: text, value },
                Statement::Initialize {
                    local: offset,
                    value: integer(0, Scalar::Usize, span),
                },
                Statement::Initialize {
                    local: length,
                    value: primitive(word, ir::PrimitiveOp::ByteLen, vec![self.local(text, span)]),
                },
                Statement::While {
                    condition: binary(
                        Binary::Less,
                        self.local(offset, span),
                        self.local(length, span),
                        Scalar::Usize,
                        span,
                    ),
                    body,
                    span,
                },
            ],
            locals: vec![text, offset, length],
            returns: false,
        }))
    }

    fn assignment(
        &mut self,
        target: &Expr,
        op: AssignOp,
        value: &Expr,
    ) -> Result<Statement, Diagnostic> {
        let span = self.span(target);
        let (target, shared) = unshare(target);
        let operation = compound(op);
        if matches!(target.kind, ExprKind::Field { .. } | ExprKind::Index { .. }) {
            let (local, path, ty) = self.place(target)?;
            if operation.is_none() && (!shared || !matches!(ty, Type::Cell(_))) {
                let mut value = cell(self.expr(value, Some(&source_type(&ty)))?, false);
                if matches!(ty, Type::CellArray(..))
                    && let Some(bounds) = self.binding_dimensions.get(&local)
                    && path
                        .iter()
                        .all(|step| matches!(step, ir::CellProjection::Index(_)))
                {
                    self.contextualize_empty(&mut value, bounds, path.len());
                }
                // Rebinding a field replaces its array value. Rebinding a row
                // or mutating shared array contents must preserve the shape.
                let dynamic_shape_depth =
                    if !shared && matches!(path.last(), Some(ir::CellProjection::Field(_))) {
                        0
                    } else {
                        ty.dynamic_shape_depth()
                    };
                return Ok(Statement::CellPathRebind {
                    local,
                    path,
                    value,
                    shared,
                    dynamic_shape_depth,
                    span,
                });
            }
            let Type::Cell(scalar) = ty else {
                return Err(Diagnostic::new(
                    span,
                    "projected writes currently require a scalar field or element",
                ));
            };
            let value = self.scalar(value, Some(scalar))?;
            if let Some(operation) = operation {
                require_arithmetic(scalar, operation, span)?;
            }
            return Ok(Statement::CellPathUpdate {
                local,
                path,
                value,
                compound: operation,
                shared,
                span,
            });
        }
        let ExprKind::Name(path) = &target.kind else {
            return Err(Diagnostic::new(
                span,
                "assignment requires a local binding or array element",
            ));
        };
        let local = self.lookup(path, span)?;
        self.hover_local(target.span, local);
        let declared = self.locals[local].ty.clone();
        let Type::Cell(scalar) = declared else {
            if operation.is_some() {
                return Err(Diagnostic::new(
                    span,
                    "compound assignment requires a numeric scalar",
                ));
            }
            let value = cell(self.expr(value, Some(&declared))?, false);
            let value = self.check_dimensions(
                value,
                self.binding_dimensions
                    .get(&local)
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
                span,
            );
            if shared {
                return Ok(Statement::CellPathRebind {
                    local,
                    path: Vec::new(),
                    value,
                    shared,
                    dynamic_shape_depth: declared.dynamic_shape_depth(),
                    span,
                });
            }
            return Ok(Statement::Assign { local, value });
        };
        if let Some(operation) = operation {
            require_arithmetic(scalar, operation, span)?;
            let left = read(self.local(local, span));
            let right = self.scalar(value, Some(scalar))?;
            let value = binary(operation, left, right, scalar, span);
            return Ok(Statement::CellUpdate {
                local,
                value,
                shared,
            });
        }
        if shared {
            let value = self.scalar(value, Some(scalar))?;
            return Ok(Statement::CellUpdate {
                local,
                value,
                shared,
            });
        }
        let value = self.expr(value, Some(&Type::Scalar(scalar)))?;
        Ok(Statement::Assign {
            local,
            value: cell(value, false),
        })
    }

    fn scalar(&mut self, value: &Expr, expected: Option<Scalar>) -> Result<Expression, Diagnostic> {
        let mut value = read(self.expr(value, expected.map(Type::Scalar).as_ref())?);
        if expression_terminates(&value) {
            value.ty = Type::Scalar(expected.or_else(|| value.ty.scalar()).unwrap_or(I32));
        }
        if !matches!(value.ty, Type::Scalar(_)) {
            return Err(Diagnostic::new(value.span, "expected a scalar value"));
        }
        Ok(value)
    }

    fn expr(&mut self, value: &Expr, expected: Option<&Type>) -> Result<Expression, Diagnostic> {
        let expanded = expected.and_then(|ty| self.compiler.records.expand_edge(ty));
        let expected = expanded.as_ref().or(expected);
        self.nested_lowering(self.span(value), |checker| {
            checker.expr_inner(value, expected)
        })
    }

    fn expr_inner(
        &mut self,
        value: &Expr,
        expected: Option<&Type>,
    ) -> Result<Expression, Diagnostic> {
        let span = self.span(value);
        let expected_scalar = expected.and_then(Type::scalar);
        let mut lowered = match &value.kind {
            ExprKind::Literal(Literal::Integer(raw)) => number(raw, false, expected_scalar, span)?,
            ExprKind::Literal(Literal::Bool(value)) => {
                expression(Type::Scalar(Scalar::Bool), IrExpr::Boolean(*value), span)
            }
            ExprKind::Literal(Literal::Unit) => unit(span),
            ExprKind::Name(path) => match self.enum_variant(path, &[], expected, span)? {
                Some(value) => value,
                None => {
                    let local = self.lookup(path, span)?;
                    self.hover_local(value.span, local);
                    self.local(local, span)
                }
            },
            ExprKind::Array(values) => self.array(values, expected, span)?,
            ExprKind::ArrayRepeat { value, count } => {
                self.array_repeat(value, count, expected, span)?
            }
            ExprKind::Index { base, index } => self.index(base, index, span)?,
            ExprKind::Call { callee, args } => {
                let result = self.call(callee, args, expected, span)?;
                if let Some((_, collector)) = &mut self.compiler.hovers {
                    let function = match &result.kind {
                        IrExpr::CellMethodCall {
                            callee: ir::ReceiverCallee::Function(f),
                            ..
                        }
                        | IrExpr::Call { function: f, .. } => Some(*f),
                        _ => None,
                    };
                    if let Some(f) = function
                        && let Some(site) =
                            self.compiler.functions[self.compiler.instances[f].declaration].source
                    {
                        collector.calls.push((callee.span, site.name.start));
                    }
                }
                result
            }
            ExprKind::Binary { left, op, right } => {
                self.binary_expr(*op, left, right, expected_scalar, span)?
            }
            ExprKind::Unary {
                op: UnaryOp::Neg,
                value,
            } => {
                if let ExprKind::Literal(Literal::Integer(raw)) = &value.kind {
                    number(raw, true, expected_scalar, span)?
                } else {
                    let value = self.scalar(value, expected_scalar)?;
                    let scalar = value.ty.scalar().unwrap();
                    if !scalar.signed() && !scalar.floating() {
                        return Err(Diagnostic::new(
                            span,
                            "negation requires a signed numeric operand",
                        ));
                    }
                    expression(
                        value.ty.clone(),
                        IrExpr::CheckedNegate(Box::new(value)),
                        span,
                    )
                }
            }
            ExprKind::Unary {
                op: UnaryOp::Not,
                value,
            } => {
                let value = self.scalar(value, Some(Scalar::Bool))?;
                expression(value.ty.clone(), IrExpr::Not(Box::new(value)), span)
            }
            ExprKind::If { condition, yes, no } => {
                let condition = self.scalar(condition, Some(Scalar::Bool))?;
                if expression_terminates(&condition) {
                    return expression_type(condition, expected, span);
                }
                let (then_block, then_value, else_block, else_value) =
                    if expected.is_none() && unconstrained_block(yes) && !unconstrained_block(no) {
                        let (else_block, else_value) = self.value_block(no, None, span)?;
                        let context = (!else_block.returns).then(|| source_type(&else_value.ty));
                        let (then_block, then_value) =
                            self.value_block(yes, context.as_ref(), span)?;
                        (then_block, then_value, else_block, else_value)
                    } else {
                        let (then_block, then_value) = self.value_block(yes, expected, span)?;
                        let context = (!then_block.returns).then(|| source_type(&then_value.ty));
                        let (else_block, else_value) =
                            self.value_block(no, expected.or(context.as_ref()), span)?;
                        (then_block, then_value, else_block, else_value)
                    };
                let yielded = if then_block.returns {
                    &else_value
                } else {
                    &then_value
                };
                let ty = expected
                    .filter(|ty| ty.dynamic_shape_depth() > 0)
                    .cloned()
                    .unwrap_or_else(|| yielded.ty.clone());
                expression(
                    ty,
                    IrExpr::IfValue {
                        condition: Box::new(condition),
                        then_block,
                        then_value: Box::new(then_value),
                        else_block,
                        else_value: Box::new(else_value),
                    },
                    span,
                )
            }
            ExprKind::Block(block) => {
                let (then_block, then_value) = self.value_block(block, expected, span)?;
                block_value(then_block, then_value, span)
            }
            ExprKind::Share(_) => {
                return Err(Diagnostic::new(
                    span,
                    "`&` requires a function argument or write target",
                ));
            }
            ExprKind::Literal(Literal::Char(value)) => {
                integer(i128::from(u32::from(*value)), Scalar::Char, span)
            }
            ExprKind::Literal(Literal::String(value)) => {
                expression(Type::Scalar(Scalar::Str), IrExpr::Text(value.clone()), span)
            }
            ExprKind::Literal(Literal::Float(raw)) => scalars::float(raw, expected_scalar, span)?,
            ExprKind::Slice {
                base,
                start,
                end,
                inclusive,
            } => self.slice(base, start, end, *inclusive, span)?,
            ExprKind::Match { subjects, cases } => {
                self.match_value(subjects, cases, expected, span)?
            }
            ExprKind::Field { receiver, name } => {
                let implicit = receiver.is_none();
                let receiver = self.receiver(receiver.as_deref(), span)?;
                if expression_terminates(&receiver) {
                    return expression_type(receiver, expected, span);
                }
                let (field, ty) = record_field(&receiver.ty, name, span)?;
                if implicit {
                    self.compiler.hover(value.span, name, &ty);
                }
                expression(
                    ty,
                    IrExpr::CellRecordField {
                        receiver: Box::new(receiver),
                        field,
                    },
                    span,
                )
            }
            ExprKind::Record { ty, fields } => {
                let named = ty
                    .as_ref()
                    .map(|ty| self.compiler.annotation(ty, &self.generics, span))
                    .transpose()?;
                self.record(fields, named.as_ref().or(expected), span)?
            }
            ExprKind::Lambda { .. } => {
                return Err(Diagnostic::new(
                    span,
                    "this expression is not implemented in redesign lowering",
                ));
            }
        };
        if let Some(ty) = self.compiler.records.expand_edge(&lowered.ty) {
            lowered.ty = ty;
        }
        expression_type(lowered, expected, span)
    }

    fn value_block(
        &mut self,
        block: &ast::Block,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<(ir::Block, Expression), Diagnostic> {
        self.scopes.push(HashMap::new());
        self.value_loop_depths.push(self.loops.len());
        let mut lowered = self.block_contents(block, Tail::Deferred)?;
        let value = match &block.tail {
            Some(value) if lowered.returns => {
                return Err(Diagnostic::new(self.span(value), "unreachable expression"));
            }
            Some(value) => self.expr(value, expected)?,
            None => unit(span),
        };
        let value = if expression_terminates(&value) {
            lowered.returns = true;
            lowered.statements.push(Statement::Evaluate(value));
            unit(span)
        } else {
            value
        };
        self.value_loop_depths.pop();
        lowered
            .locals
            .extend(self.scopes.pop().unwrap().into_values());
        lowered.locals.sort_unstable();
        if lowered.returns {
            return Ok((lowered, value));
        }
        let source = source_type(&value.ty);
        require_type(expected, &source, span)?;
        if !matches!(
            source,
            Type::Scalar(_)
                | Type::Unit
                | Type::CellArray(..)
                | Type::CellEnum { .. }
                | Type::CellRecord { .. }
        ) {
            return Err(Diagnostic::new(
                span,
                "this type cannot be yielded from a value block",
            ));
        }
        Ok((lowered, cell(value, false)))
    }

    fn receiver(&mut self, receiver: Option<&Expr>, span: Span) -> Result<Expression, Diagnostic> {
        if let Some(receiver) = receiver {
            self.expr(receiver, None)
        } else {
            Ok(self.local(self.implicit_receiver(span)?, span))
        }
    }

    fn implicit_receiver(&self, span: Span) -> Result<usize, Diagnostic> {
        self.lookup(&[records::RECEIVER.to_string()], span)
            .map_err(|_| {
                Diagnostic::new(
                    span,
                    "an implicit receiver is available only inside an instance method",
                )
            })
    }

    fn place(
        &mut self,
        value: &Expr,
    ) -> Result<(usize, Vec<ir::CellProjection>, Type), Diagnostic> {
        let receiver = self.rooted_method_receiver(value, false)?;
        match receiver.access {
            ir::CellReceiver::Place { local, path } => Ok((local, path, receiver.ty)),
            ir::CellReceiver::Value(_) => Err(Diagnostic::new(
                self.span(value),
                "a string character is read-only",
            )),
        }
    }

    fn rooted_method_receiver(
        &mut self,
        value: &Expr,
        shared: bool,
    ) -> Result<MethodReceiver, Diagnostic> {
        let span = self.span(value);
        let (local, path, ty) = match &value.kind {
            ExprKind::Name(path) => {
                let local = self.lookup(path, span)?;
                self.hover_local(value.span, local);
                (local, Vec::new(), self.locals[local].ty.clone())
            }
            ExprKind::Field { receiver, name } => {
                let (local, mut path, ty) = if let Some(receiver) = receiver {
                    self.place(receiver)?
                } else {
                    let local = self.implicit_receiver(span)?;
                    (local, Vec::new(), self.locals[local].ty.clone())
                };
                let (field, ty) = record_field(&ty, name, span)?;
                let ty = self.compiler.records.expand_edge(&ty).unwrap_or(ty);
                if receiver.is_none() {
                    self.compiler.hover(value.span, name, &ty);
                }
                path.push(ir::CellProjection::Field(field));
                (local, path, ty)
            }
            ExprKind::Index { base, index } => {
                let (local, mut path, ty) = self.place(base)?;
                let index = self.scalar(index, Some(Scalar::Usize))?;
                if matches!(ty, Type::Scalar(Scalar::Str) | Type::Cell(Scalar::Str)) {
                    let text = self.read_receiver(
                        MethodReceiver {
                            ty,
                            access: ir::CellReceiver::Place { local, path },
                            shared: false,
                        },
                        span,
                    );
                    return Ok(Self::method_receiver(text_index(text, index, span), shared));
                }
                let Type::CellArray(element, _) = ty else {
                    return Err(Diagnostic::new(span, "expected an array or str to index"));
                };
                path.push(ir::CellProjection::Index(Box::new(index)));
                (
                    local,
                    path,
                    self.compiler
                        .records
                        .expand_edge(&element)
                        .unwrap_or(*element),
                )
            }
            _ => {
                return Err(Diagnostic::new(
                    span,
                    "update target must be rooted in a named binding",
                ));
            }
        };
        Ok(MethodReceiver {
            ty,
            access: ir::CellReceiver::Place { local, path },
            shared,
        })
    }

    fn record(
        &mut self,
        values: &[(String, Expr)],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let Some(ty @ Type::CellRecord { fields, .. }) = expected else {
            return Err(Diagnostic::new(
                span,
                "record construction needs a record type context",
            ));
        };
        if values.len() != fields.len() {
            return Err(Diagnostic::new(
                span,
                "record construction requires exactly one value per declared field",
            ));
        }
        let mut indexed = Vec::new();
        for (name, value) in values {
            let (field, field_type) = record_field(ty, name, self.span(value))?;
            if indexed.iter().any(|(index, _)| *index == field) {
                return Err(Diagnostic::new(
                    span,
                    format!("duplicate record field `{name}`"),
                ));
            }
            let value = self.expr(value, Some(&source_type(&field_type)))?;
            indexed.push((field, cell(value, false)));
        }
        if indexed
            .iter()
            .enumerate()
            .all(|(index, (field, _))| index == *field)
        {
            let values = indexed.into_iter().map(|(_, value)| value).collect();
            return Ok(expression(ty.clone(), IrExpr::CellRecordNew(values), span));
        }
        // Preserve source-order evaluation even when the initializer orders fields differently.
        let mut block = empty_block();
        let mut slots = vec![None; fields.len()];
        for (field, value) in indexed {
            if expression_terminates(&value) {
                block.statements.push(Statement::Evaluate(value));
                block.returns = true;
                return Ok(block_value(block, unit(span), span));
            }
            let local = self.temporary(value.ty.clone(), false, "<record field>");
            block
                .statements
                .push(Statement::Initialize { local, value });
            block.locals.push(local);
            slots[field] = Some(self.local(local, span));
        }
        let values = slots
            .into_iter()
            .map(|value| value.expect("every field was given"))
            .collect();
        let value = expression(ty.clone(), IrExpr::CellRecordNew(values), span);
        Ok(block_value(block, value, span))
    }

    fn slice(
        &mut self,
        base: &Expr,
        start: &Expr,
        end: &Expr,
        inclusive: bool,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let base = read(self.expr(base, None)?);
        if expression_terminates(&base) {
            return Ok(base);
        }
        let start = self.scalar(start, Some(Scalar::Usize))?;
        let end = self.scalar(end, Some(Scalar::Usize))?;
        Ok(match &base.ty {
            Type::Scalar(Scalar::Str) => expression(
                Type::Scalar(Scalar::Str),
                IrExpr::Primitive {
                    op: ir::PrimitiveOp::TextCharSlice { inclusive },
                    args: vec![base, start, end],
                },
                span,
            ),
            Type::CellArray(element, _) => expression(
                Type::CellArray(element.clone(), None),
                IrExpr::CellArraySlice {
                    inclusive,
                    array: Box::new(base),
                    start: Box::new(start),
                    end: Box::new(end),
                },
                span,
            ),
            _ => {
                return Err(Diagnostic::new(
                    base.span,
                    "expected an array or str to slice",
                ));
            }
        })
    }

    fn index(&mut self, base: &Expr, index: &Expr, span: Span) -> Result<Expression, Diagnostic> {
        let base = self.expr(base, None)?;
        if expression_terminates(&base) {
            return Ok(base);
        }
        let index = self.scalar(index, Some(Scalar::Usize))?;
        match &base.ty {
            Type::Scalar(Scalar::Str) | Type::Cell(Scalar::Str) => {
                Ok(text_index(base, index, span))
            }
            Type::CellArray(element, _) => Ok(expression(
                *element.clone(),
                IrExpr::CellArrayIndex {
                    array: Box::new(base),
                    index: Box::new(index),
                },
                span,
            )),
            _ => Err(Diagnostic::new(
                base.span,
                "expected an array or str to index",
            )),
        }
    }

    fn array_repeat(
        &mut self,
        value: &Expr,
        count: &Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let mut length = self.scalar(count, Some(Scalar::Usize))?;
        if expression_terminates(&length) {
            return Ok(length);
        }
        let fixed_length = constant_array_length(count);
        if let Some(count) = fixed_length {
            length = integer(count as i128, Scalar::Usize, length.span);
        }
        let element = match expected {
            Some(Type::CellArray(element, _)) => Some(source_type(element)),
            _ => None,
        };
        let mut seed = self.expr(value, element.as_ref())?;
        if seed.ty == Type::Unit
            && fixed_length.is_some_and(|count| count > 0)
            && expression_terminates(&seed)
        {
            // The initializer cannot yield an element. The array is still
            // allocated and checked before execution reaches the initializer.
            seed.ty = Type::Cell(I32);
        }
        let ty = array_type(seed.ty.clone(), fixed_length, span)?;
        Ok(expression(
            ty,
            IrExpr::Primitive {
                op: ir::PrimitiveOp::ArrayRepeat,
                args: vec![length, cell(seed, false)],
            },
            span,
        ))
    }

    fn array(
        &mut self,
        elements: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let mut samples = HashMap::new();
        let mut element = if let Some(Type::CellArray(element, _)) = expected {
            source_type(element)
        } else {
            let mut element = None;
            for (index, sample) in elements
                .iter()
                .enumerate()
                .filter(|(_, value)| !unconstrained(value))
                .chain(
                    elements
                        .iter()
                        .enumerate()
                        .filter(|(_, value)| unconstrained(value)),
                )
            {
                let lowered = self.expr(sample, None)?;
                if !expression_terminates(&lowered) {
                    element = Some(source_type(&lowered.ty));
                }
                samples.insert(index, lowered);
                if element.is_some() {
                    break;
                }
            }
            if let Some(element) = element {
                element
            } else if let Some(first) = samples.remove(&0) {
                return Ok(first);
            } else {
                return Err(Diagnostic::new(
                    span,
                    "an empty array requires an element type",
                ));
            }
        };
        let mut values = Vec::with_capacity(elements.len());
        for (index, value) in elements.iter().enumerate() {
            let value = if let Some(value) = samples.remove(&index) {
                let span = value.span;
                expression_type(value, Some(&element), span)?
            } else {
                self.expr(value, Some(&element))?
            };
            if matches!(element, Type::CellArray(..)) {
                // Keep fixed dimensions discovered in any row, including later rows.
                element = value.ty.clone();
            }
            values.push(cell(value, false));
        }
        if matches!(element, Type::CellArray(..)) && values.iter().any(|v| v.ty != element) {
            values = values
                .into_iter()
                .map(|row| {
                    let span = row.span;
                    expression_type(row, Some(&element), span)
                })
                .collect::<Result<_, _>>()?;
        }
        let array = array_type(element, Some(elements.len()), span)?;
        Ok(expression(array, IrExpr::CellArrayNew(values), span))
    }

    fn call(
        &mut self,
        callee: &Expr,
        arguments: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if let Some(value) = self.closure_constructor(callee, arguments, span)? {
            return Ok(value);
        }
        match &callee.kind {
            ExprKind::Field { .. } => self.field_call(callee, arguments, expected, span),
            ExprKind::Name(path) => {
                if let Some(value) = self.storage_call(path, arguments, span)? {
                    return Ok(value);
                }
                if let Some(value) = self.time_call(path, arguments, span)? {
                    return Ok(value);
                }
                if path == &[crate::redesign_prepare::THREAD_COUNT] {
                    if !arguments.is_empty() {
                        return Err(Diagnostic::new(span, "thread count takes no arguments"));
                    }
                    self.worker_effect("thread_count");
                    return Ok(expression(
                        Type::Scalar(Scalar::Usize),
                        IrExpr::ThreadCount,
                        span,
                    ));
                }
                if path == &[crate::redesign_prepare::SYNC_DISPATCH] {
                    return self.sync_call(arguments, span);
                }
                if path == &["stdlib::thread::parallel"] {
                    return self.parallel(arguments, span);
                }
                if let Some(value) = self.primitive_call(path, arguments, span)? {
                    return Ok(value);
                }
                if let [name] = path.as_slice()
                    && matches!(
                        name.as_str(),
                        crate::redesign_prepare::READ_BUFFER
                            | crate::redesign_prepare::WRITE_BUFFER
                    )
                {
                    return self.c_buffer_call(
                        arguments,
                        name == crate::redesign_prepare::WRITE_BUFFER,
                        span,
                    );
                }
                if let [name] = path.as_slice()
                    && matches!(
                        name.as_str(),
                        crate::redesign_prepare::C_TEXT
                            | crate::redesign_prepare::HOST_TEXT
                            | crate::redesign_prepare::HOST_BYTES
                    )
                {
                    return self.c_text_call(
                        arguments,
                        name != crate::redesign_prepare::C_TEXT,
                        name == crate::redesign_prepare::HOST_BYTES,
                        span,
                    );
                }
                if let Some(output) = self.output_call(path, arguments, span)? {
                    let mut block = empty_block();
                    block.returns = effect_terminates(&output);
                    block.statements.push(output);
                    return Ok(block_value(block, unit(span), span));
                }
                if let [name] = path.as_slice()
                    && matches!(
                        name.as_str(),
                        crate::redesign_prepare::READ | crate::redesign_prepare::READLN
                    )
                {
                    return self.read_input(
                        arguments,
                        name == crate::redesign_prepare::READLN,
                        span,
                    );
                }
                if let Some(variant) = self.enum_variant(path, arguments, expected, span)? {
                    return Ok(variant);
                }
                let (name, parent) = path
                    .split_last()
                    .ok_or_else(|| Diagnostic::new(span, "missing function name"))?;
                if parent.is_empty() {
                    if let Some(local) = self
                        .scopes
                        .iter()
                        .rev()
                        .find_map(|scope| scope.get(name))
                        .copied()
                    {
                        self.hover_local(callee.span, local);
                        self.call_record(self.local(local, span), arguments, expected, span)
                    } else {
                        self.invoke(name, None, arguments, expected, span)
                    }
                } else {
                    self.invoke(
                        &records::static_key(&parent.join("::"), name),
                        None,
                        arguments,
                        expected,
                        span,
                    )
                }
            }
            _ if is_receiver_place(callee) => {
                let (local, path, ty) = self.place(callee)?;
                self.call_callable(
                    MethodReceiver {
                        ty,
                        access: ir::CellReceiver::Place { local, path },
                        shared: false,
                    },
                    arguments,
                    expected,
                    span,
                )
            }
            _ => {
                let callable = self.expr(callee, None)?;
                if expression_terminates(&callable) {
                    return Ok(callable);
                }
                self.call_record(callable, arguments, expected, span)
            }
        }
    }

    fn call_record(
        &mut self,
        receiver: Expression,
        arguments: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        self.call_callable(
            Self::method_receiver(receiver, false),
            arguments,
            expected,
            span,
        )
    }

    fn field_call(
        &mut self,
        callee: &Expr,
        arguments: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let ExprKind::Field { receiver, name } = &callee.kind else {
            unreachable!("checked field call syntax");
        };
        let (receiver, shared) = receiver.as_deref().map_or((None, false), |value| {
            let (value, shared) = unshare(value);
            (Some(value), shared)
        });
        let resolved = if let Some(receiver) = receiver
            && is_receiver_place(receiver)
        {
            self.rooted_method_receiver(receiver, shared)?
        } else {
            let value = self.receiver(receiver, span)?;
            if expression_terminates(&value) {
                return Ok(value);
            }
            Self::method_receiver(value, shared)
        };
        if matches!(name.as_str(), "unwrap" | "is_ok" | "is_err" | "unwrap_or")
            && matches!(&resolved.ty, Type::CellEnum { name, .. } if name.starts_with("Result<"))
        {
            let span = self
                .compiler
                .locations
                .span(callee.span.end.saturating_sub(name.len()));
            return self.result_method(resolved, name, arguments, span);
        }
        if let Type::Scalar(scalar) | Type::Cell(scalar) = resolved.ty {
            if scalar == Scalar::Str
                && let Some(method) = self.compiler.records.text_method(name)
            {
                let method = method.to_owned();
                if shared {
                    return Err(Diagnostic::new(
                        span,
                        format!("primitive method `{name}` does not take a shared receiver"),
                    ));
                }
                return self.invoke(&method, Some(resolved), arguments, expected, span);
            }
            return self.primitive_method(resolved, scalar, name, arguments, span);
        }
        if name == "len" && matches!(resolved.ty, Type::CellArray(..)) {
            if shared || !arguments.is_empty() {
                return Err(Diagnostic::new(
                    span,
                    "`len` takes no arguments and needs no shared access",
                ));
            }
            let lowered = self.receiver(receiver, span)?;
            return Ok(expression(
                Type::Scalar(Scalar::Usize),
                IrExpr::CellArrayLength(Box::new(lowered)),
                span,
            ));
        }
        if let Type::CellRecord { name: record, .. } = &resolved.ty
            && self.compiler.classes.candidates(record, name).is_empty()
            && !self
                .compiler
                .names
                .contains_key(&records::method_key(record, name))
            && let Ok((field, ty)) = record_field(&resolved.ty, name, span)
        {
            let access = match resolved.access {
                ir::CellReceiver::Place { local, mut path } => {
                    path.push(ir::CellProjection::Field(field));
                    ir::CellReceiver::Place { local, path }
                }
                ir::CellReceiver::Value(receiver) => ir::CellReceiver::Value(Box::new(expression(
                    ty.clone(),
                    IrExpr::CellRecordField { receiver, field },
                    span,
                ))),
            };
            return self.call_callable(
                MethodReceiver { ty, access, shared },
                arguments,
                expected,
                span,
            );
        }
        let mut name = name.clone();
        if receiver.is_none()
            && let Some(class) = self
                .compiler
                .classes
                .implementation_methods
                .get(&self.compiler.functions[self.declaration].name)
            && self.compiler.classes.has_method(class, &name)
        {
            name = format!("{class}::{name}");
        }
        // A bound identifies its class even if the concrete argument
        // implements another class with a method of the same name.
        if let ir::CellReceiver::Place { local, path } = &resolved.access
            && path.is_empty()
        {
            let f = &self.compiler.functions[self.declaration];
            if let Some(annotation) = f.params.get(*local).and_then(|p| p.ty.as_ref())
                && let Some(parameter) = declared_generic(annotation, &f.generics)
                && let Some((_, class)) = f.bounds.iter().find(|(p, _)| p == parameter)
            {
                let class = class.path.join("::");
                if self.compiler.classes.has_method(&class, &name) {
                    name = format!("{class}::{name}");
                }
            }
        }
        self.method(resolved, &name, arguments, expected, span)
    }

    fn call_callable(
        &mut self,
        receiver: MethodReceiver,
        arguments: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        if !matches!(&receiver.ty, Type::CellRecord { name, .. } if name.starts_with("#closure")) {
            return Err(Diagnostic::new(span, "this value is not callable"));
        }
        self.method(receiver, "invoke", arguments, expected, span)
    }

    fn method_receiver(receiver: Expression, shared: bool) -> MethodReceiver {
        let ty = receiver.ty.clone();
        let access = match receiver.kind {
            IrExpr::Local(local) => ir::CellReceiver::Place {
                local,
                path: Vec::new(),
            },
            _ => ir::CellReceiver::Value(Box::new(receiver)),
        };
        MethodReceiver { ty, access, shared }
    }

    fn method(
        &mut self,
        receiver: MethodReceiver,
        name: &str,
        arguments: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let Type::CellRecord { name: record, .. } = &receiver.ty else {
            return Err(Diagnostic::new(
                span,
                format!(
                    "type `{}` has no method `{name}`",
                    source_type(&receiver.ty)
                ),
            ));
        };
        let inherent = records::method_key(record, name);
        let candidates = self.compiler.classes.candidates(record, name);
        let method = match candidates {
            _ if self.compiler.names.contains_key(&inherent) => inherent,
            [] => inherent,
            [class] => records::method_key(record, &format!("{class}::{name}")),
            _ => {
                return Err(Diagnostic::new(
                    span,
                    format!(
                        "ambiguous method `{name}` on `{record}`; qualify the class ({})",
                        candidates.join(", ")
                    ),
                ));
            }
        };
        self.invoke(&method, Some(receiver), arguments, expected, span)
    }

    fn invoke(
        &mut self,
        name: &str,
        receiver: Option<MethodReceiver>,
        arguments: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let Some(&function) = self.compiler.names.get(name) else {
            if receiver.is_none()
                && let Some(path) = self.compiler.enums.result_shorthand(name)
                && let Some(value) = self.enum_variant(&path, arguments, expected, span)?
            {
                return Ok(value);
            }
            return Err(Diagnostic::new(span, format!("unknown function `{name}`")));
        };
        if function == self.compiler.entry {
            return Err(Diagnostic::new(span, "the entry function cannot be called"));
        }
        let template = &self.compiler.functions[function];
        let scalar_method = name.starts_with(records::SCALAR_METHOD);
        if (name.starts_with("#method:") || name.starts_with("#associated:") || scalar_method)
            && !name.starts_with("#method:#closure")
            && !template.public
            && self.module != crate::redesign_prepare::module_of(name)
            && !self
                .compiler
                .classes
                .default_can_call(&self.compiler.functions[self.declaration].name, name)
        {
            return Err(Diagnostic::new(
                span,
                "this method is private to its defining module",
            ));
        }
        let parameter_offset = usize::from(receiver.is_some());
        let params = &template.params[parameter_offset..];
        let Some(expanded) = variadics::parameters(params, arguments.len()) else {
            let variadic = params.iter().any(|param| param.variadic.is_some());
            return Err(Diagnostic::new(
                span,
                format!(
                    "`{name}` expects {}{} arguments, got {}",
                    if variadic { "at least " } else { "" },
                    params.len() - usize::from(variadic),
                    arguments.len()
                ),
            ));
        };
        let mut generics = HashMap::new();
        let mut parameters = Vec::new();
        if let Some(receiver) = &receiver {
            if let Some(ty) = &template.params[0].ty {
                self.compiler.records.infer_arguments(
                    ty,
                    &receiver.ty,
                    &template.generics,
                    &mut generics,
                );
            }
            parameters.push(source_type(&receiver.ty));
        }
        if let (Some(expected), Some(ty)) = (expected, &template.return_type) {
            self.compiler
                .records
                .infer_arguments(ty, expected, &template.generics, &mut generics);
        }
        let mut lowered = Vec::new();
        for (argument, parameter) in arguments.iter().zip(expanded) {
            let (argument, shared) = unshare(argument);
            let annotation = parameter.ty.as_ref().filter(|_| {
                parameter
                    .variadic
                    .as_ref()
                    .is_none_or(|pack| pack.mapping.is_none())
            });
            let (value, actual) = if let Some(ty) = annotation {
                if has_unknown_parameter(ty, &template.generics, &generics) {
                    let value = self.expr(argument, None)?;
                    if expression_terminates(&value) {
                        return self.diverging_invocation(
                            variadic_call::PartialCall {
                                declaration: function,
                                parameters: &parameters,
                                generics: &generics,
                                total: arguments.len() + parameter_offset,
                                expected,
                            },
                            receiver,
                            lowered,
                            value,
                            span,
                        );
                    }
                    self.compiler.records.infer_arguments(
                        ty,
                        &value.ty,
                        &template.generics,
                        &mut generics,
                    );
                    if has_unknown_parameter(ty, &template.generics, &generics) {
                        return Err(Diagnostic::new(
                            span,
                            "could not infer every function type parameter from its arguments",
                        ));
                    }
                    let actual = self.compiler.binding_annotation(ty, &generics, span)?;
                    (
                        expression_type(value, Some(&actual), self.span(argument))?,
                        actual,
                    )
                } else {
                    let actual = self.compiler.binding_annotation(ty, &generics, span)?;
                    (self.expr(argument, Some(&actual))?, actual)
                }
            } else {
                let value = self.expr(argument, None)?;
                let actual = source_type(&value.ty);
                (value, actual)
            };
            if expression_terminates(&value) {
                return self.diverging_invocation(
                    variadic_call::PartialCall {
                        declaration: function,
                        parameters: &parameters,
                        generics: &generics,
                        total: arguments.len() + parameter_offset,
                        expected,
                    },
                    receiver,
                    lowered,
                    value,
                    span,
                );
            }
            if shared
                && !matches!(
                    value.ty,
                    Type::Cell(_)
                        | Type::CellArray(..)
                        | Type::CellRecord { .. }
                        | Type::CellEnum { .. }
                )
            {
                return Err(Diagnostic::new(
                    value.span,
                    "shared-write arguments require a reference to a cell",
                ));
            }
            parameters.push(actual);
            lowered.push(cell(value, shared));
        }
        if generics.len() != template.generics.len() {
            return Err(Diagnostic::new(
                span,
                "could not infer every function type parameter from its arguments",
            ));
        }
        if let Some((position, arms)) = params
            .iter()
            .enumerate()
            .find_map(|(i, p)| Some((i, p.variadic.as_ref()?.mapping.as_ref()?)))
        {
            let count = arguments.len() - (params.len() - 1);
            for (i, argument) in arguments[position..position + count].iter().enumerate() {
                self.compiler.select_mapping_arm(
                    arms,
                    &parameters[parameter_offset + position + i],
                    &generics,
                    self.span(argument),
                )?;
            }
        }
        if self.compiler.return_probe.is_some() {
            let ty = self
                .compiler
                .probe_signature(function, &parameters, &generics)
                .ok_or_else(|| Diagnostic::new(span, "return type is still unknown"))?;
            // Only the type is inspected during a probe. This expression is discarded.
            return Ok(expression(return_abi(ty, false), IrExpr::Unit, span));
        }
        if self.mapper_preview {
            // Previewing an arm only establishes its type and control flow.
            // Checking another body here can re-enter the current function
            // before its mapper signatures have been registered.
            let ty = self.compiler.preview_mapping_call(
                function,
                &parameters,
                &generics,
                expected,
                span,
            )?;
            return Ok(expression(return_abi(ty, false), IrExpr::Unit, span));
        }
        let function = self
            .compiler
            .ensure(function, parameters, generics, expected, span)?;
        let caller = *self
            .compiler
            .active_calls
            .last()
            .expect("lowering a caller");
        self.compiler.instances[caller]
            .callees
            .push((function, span));
        let result = self.compiler.instances[function]
            .result
            .clone()
            .expect("checked or forward-declared result");
        let mut receiver = receiver;
        if scalar_method {
            let value = self.read_receiver(receiver.take().expect("scalar method receiver"), span);
            lowered.insert(0, cell(value, false));
        }
        let mappers = self.compiler.instances[function].mappers.clone();
        if !mappers.is_empty() {
            return Ok(self.mapped_call(
                receiver,
                lowered,
                variadic_call::MappedCall {
                    target: Some(function),
                    mappers: &mappers,
                    result,
                },
                span,
            ));
        }
        let kind = if let Some(receiver) = receiver {
            IrExpr::CellMethodCall {
                callee: ir::ReceiverCallee::Function(function),
                receiver: receiver.access,
                arguments: lowered,
                shared: receiver.shared,
            }
        } else {
            IrExpr::Call {
                function,
                arguments: lowered,
            }
        };
        Ok(expression(result, kind, span))
    }

    fn read_receiver(&self, receiver: MethodReceiver, span: Span) -> Expression {
        match receiver.access {
            ir::CellReceiver::Value(value) => *value,
            ir::CellReceiver::Place { local, path } => {
                path.into_iter()
                    .fold(self.local(local, span), |base, projection| {
                        let (ty, kind) = match projection {
                            ir::CellProjection::Index(index) => {
                                let Type::CellArray(element, _) = &base.ty else {
                                    unreachable!("checked receiver index");
                                };
                                (
                                    (**element).clone(),
                                    IrExpr::CellArrayIndex {
                                        array: Box::new(base),
                                        index,
                                    },
                                )
                            }
                            ir::CellProjection::Field(field) => {
                                let Type::CellRecord { fields, .. } = &base.ty else {
                                    unreachable!("checked receiver field");
                                };
                                (
                                    fields[field].1.clone(),
                                    IrExpr::CellRecordField {
                                        receiver: Box::new(base),
                                        field,
                                    },
                                )
                            }
                        };
                        let ty = self.compiler.records.expand_edge(&ty).unwrap_or(ty);
                        expression(ty, kind, span)
                    })
            }
        }
    }

    // A non-completing argument provides no type to specialize the callee.
    // Evaluate the receiver projection and earlier arguments in source order.
    fn diverging_call(
        &self,
        receiver: Option<MethodReceiver>,
        earlier: Vec<Expression>,
        argument: Expression,
        span: Span,
    ) -> Expression {
        let receiver = receiver.map(|receiver| self.read_receiver(receiver, span));
        if receiver.is_none() && earlier.is_empty() {
            return argument;
        }
        let block = ir::Block {
            statements: receiver
                .into_iter()
                .chain(earlier)
                .chain([argument])
                .map(Statement::Evaluate)
                .collect(),
            locals: Vec::new(),
            returns: true,
        };
        block_value(block, unit(span), span)
    }

    fn binary_expr(
        &mut self,
        op: BinaryOp,
        left: &Expr,
        right: &Expr,
        context: Option<Scalar>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let operation = binary_op(op);
        let preferred = if operation.logical() {
            Some(Scalar::Bool)
        } else if operation.arithmetic() || operation.bitwise() {
            context
        } else {
            None
        };
        let (left, right, scalar) =
            if preferred.is_none() && unconstrained(left) && !unconstrained(right) {
                let right = self.scalar(right, None)?;
                let scalar = (!expression_terminates(&right)).then(|| right.ty.scalar().unwrap());
                let left = self.scalar(left, scalar)?;
                let scalar = left.ty.scalar().unwrap();
                (left, right, scalar)
            } else {
                let left = self.scalar(left, preferred)?;
                let scalar = (!expression_terminates(&left)).then(|| left.ty.scalar().unwrap());
                let right = self.scalar(right, preferred.or(scalar))?;
                let scalar = right.ty.scalar().unwrap();
                (left, right, scalar)
            };
        if scalar == Scalar::Octets {
            return Err(Diagnostic::new(
                span,
                "binary storage does not support scalar operators",
            ));
        }
        if operation.arithmetic() {
            require_arithmetic(scalar, operation, span)?;
        }
        if operation.bitwise() && !scalar.integer() {
            return Err(Diagnostic::new(
                span,
                "bitwise operators require integer operands",
            ));
        }
        if matches!(scalar, Scalar::Bool | Scalar::Str)
            && !operation.logical()
            && !matches!(operation, Binary::Equal | Binary::NotEqual)
        {
            return Err(Diagnostic::new(
                span,
                "this comparison is not defined for these operands",
            ));
        }
        Ok(binary(operation, left, right, scalar, span))
    }
}

fn require_arithmetic(scalar: Scalar, operation: Binary, span: Span) -> Result<(), Diagnostic> {
    if scalar.integer() || scalar.floating() && operation != Binary::Remainder {
        Ok(())
    } else {
        Err(Diagnostic::new(
            span,
            format!("{operation:?} is not defined for {scalar}"),
        ))
    }
}

fn supported_scalar(name: &str) -> Option<Scalar> {
    match name {
        "bool" | "usize" | "i32" | "i64" | "u32" | "u64" => Scalar::parse(name),
        "f16" => Some(Scalar::Float(16)),
        "bf16" => Some(Scalar::BFloat16),
        "f32" => Some(Scalar::Float(32)),
        "f64" => Some(Scalar::Float(64)),
        "f128" => Some(Scalar::Float(128)),
        "char" => Some(Scalar::Char),
        "str" => Some(Scalar::Str),
        "#octets" => Some(Scalar::Octets),
        "i128" => Some(Scalar::Integer {
            bits: 128,
            signed: true,
        }),
        _ => None,
    }
}

fn record_field(ty: &Type, name: &str, span: Span) -> Result<(usize, Type), Diagnostic> {
    let Type::CellRecord {
        fields,
        name: record,
    } = ty
    else {
        return Err(Diagnostic::new(span, "field selection requires a record"));
    };
    fields
        .iter()
        .enumerate()
        .find_map(|(index, (field, ty))| (field == name).then(|| (index, ty.clone())))
        .ok_or_else(|| Diagnostic::new(span, format!("record `{record}` has no field `{name}`")))
}

fn declared_generic<'a>(ty: &'a ast::Type, generics: &[String]) -> Option<&'a str> {
    let ast::Type::Named { path, args } = ty else {
        return None;
    };
    let [name] = path.as_slice() else {
        return None;
    };
    (args.is_empty() && generics.contains(name)).then_some(name)
}

fn has_unknown_parameter(
    ty: &ast::Type,
    parameters: &[String],
    known: &HashMap<String, Type>,
) -> bool {
    if let Some(parameter) = declared_generic(ty, parameters) {
        return !known.contains_key(parameter);
    }
    match ty {
        ast::Type::Named { args, .. } => args
            .iter()
            .any(|arg| has_unknown_parameter(arg, parameters, known)),
        ast::Type::Array { element, .. } => has_unknown_parameter(element, parameters, known),
        ast::Type::Unit => false,
    }
}

struct MethodReceiver {
    ty: Type,
    access: ir::CellReceiver,
    shared: bool,
}

fn is_receiver_place(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Name(_) => true,
        ExprKind::Field { receiver, .. } => receiver.as_deref().is_none_or(is_receiver_place),
        ExprKind::Index { base, .. } => is_receiver_place(base),
        _ => false,
    }
}

fn annotation(ty: &ast::Type, span: Span) -> Result<Type, Diagnostic> {
    match ty {
        ast::Type::Unit => Ok(Type::Unit),
        ast::Type::Named { path, args } if path.len() == 1 && args.is_empty() => {
            supported_scalar(&path[0]).map(Type::Scalar).ok_or_else(|| {
                Diagnostic::new(span, format!("type `{}` is not implemented", path[0]))
            })
        }
        ast::Type::Array { element, len } => {
            let element = annotation(element, span)?;
            array_type(element, dimensions::fixed_length(len, span)?, span)
        }
        _ => Err(Diagnostic::new(span, "this type is not implemented")),
    }
}

fn origin() -> Span {
    Span::new(1, 1)
}

struct SourceLocations {
    length: usize,
    line_starts: Vec<usize>,
}

impl From<&str> for SourceLocations {
    fn from(source: &str) -> Self {
        let line_starts = std::iter::once(0)
            .chain(
                source
                    .bytes()
                    .enumerate()
                    .filter_map(|(offset, byte)| (byte == b'\n').then_some(offset + 1)),
            )
            .collect();
        Self {
            length: source.len(),
            line_starts,
        }
    }
}

impl SourceLocations {
    fn span(&self, offset: usize) -> Span {
        let offset = offset.min(self.length);
        let line = self.line_starts.partition_point(|start| *start <= offset);
        Span {
            line,
            column: offset - self.line_starts[line - 1] + 1,
            source: 0,
        }
    }
}

fn effect_terminates(statement: &Statement) -> bool {
    match statement {
        Statement::Block(block) => block.returns,
        Statement::Match { value, arms } => {
            expression_terminates(value) || arms.iter().all(|arm| arm.body.returns)
        }
        Statement::Evaluate(value)
        | Statement::Initialize { value, .. }
        | Statement::Assign { value, .. }
        | Statement::CellUpdate { value, .. }
        | Statement::Print { value, .. } => expression_terminates(value),
        Statement::CellPathRebind { path, value, .. }
        | Statement::CellPathUpdate { path, value, .. } => {
            projection_terminates(path) || expression_terminates(value)
        }
        _ => false,
    }
}

fn projection_terminates(path: &[ir::CellProjection]) -> bool {
    path.iter().any(|projection| match projection {
        ir::CellProjection::Index(index) => expression_terminates(index),
        _ => false,
    })
}

/// A returning subexpression stops the rest of an eager operation.
fn expression_terminates(value: &Expression) -> bool {
    match &value.kind {
        IrExpr::BlockValue { block, value } => block.returns || expression_terminates(value),
        IrExpr::IfValue {
            condition,
            then_block,
            else_block,
            ..
        } => expression_terminates(condition) || then_block.returns && else_block.returns,
        IrExpr::CellAccess { cell: value, .. }
        | IrExpr::CellGrant(value)
        | IrExpr::CellNew(value)
        | IrExpr::CellRead(value)
        | IrExpr::CTextCall { value, .. }
        | IrExpr::UnwrapResult(value)
        | IrExpr::CellArrayLength(value)
        | IrExpr::CheckArrayLength { array: value, .. }
        | IrExpr::CellRecordField {
            receiver: value, ..
        }
        | IrExpr::CheckedNegate(value)
        | IrExpr::Not(value) => expression_terminates(value),
        IrExpr::Primitive {
            op: ir::PrimitiveOp::ArrayRepeat,
            args,
        } => {
            expression_terminates(&args[0])
                || matches!(args[0].kind, IrExpr::Integer(count) if count > 0)
                    && expression_terminates(&args[1])
        }
        IrExpr::CellArrayNew(values)
        | IrExpr::CellRecordNew(values)
        | IrExpr::Parallel { args: values, .. }
        | IrExpr::Primitive { args: values, .. }
        | IrExpr::Storage { args: values, .. }
        | IrExpr::Call {
            arguments: values, ..
        } => values.iter().any(expression_terminates),
        IrExpr::CellArrayIndex {
            array: left,
            index: right,
        }
        | IrExpr::CheckedBinary { left, right, .. }
        | IrExpr::Compare { left, right, .. } => {
            expression_terminates(left) || expression_terminates(right)
        }
        IrExpr::Logical { left, .. } => expression_terminates(left),
        IrExpr::CellArraySlice {
            array, start, end, ..
        } => [array, start, end]
            .into_iter()
            .any(|value| expression_terminates(value)),
        IrExpr::CellMethodCall {
            callee,
            receiver,
            arguments,
            ..
        } => {
            (match receiver {
                ir::CellReceiver::Place { path, .. } => projection_terminates(path),
                ir::CellReceiver::Value(value) => expression_terminates(value),
            }) || arguments.iter().any(expression_terminates)
                || matches!(callee, ir::ReceiverCallee::Staged { body, .. } if expression_terminates(body))
        }
        _ => false,
    }
}

fn empty_block() -> ir::Block {
    ir::Block {
        statements: Vec::new(),
        locals: Vec::new(),
        returns: false,
    }
}

fn unshare(value: &Expr) -> (&Expr, bool) {
    if let ExprKind::Share(value) = &value.kind {
        (value, true)
    } else {
        (value, false)
    }
}

fn check_recursive_call(
    function: &ast::Function,
    same_instance: bool,
    span: Span,
) -> Result<(), Diagnostic> {
    if same_instance {
        return Ok(());
    }
    Err(Diagnostic::new(
        span,
        format!(
            "recursive call to `{}` changes its type specialization",
            function.name
        ),
    ))
}

fn return_abi(ty: Type, entry: bool) -> Type {
    match ty {
        Type::Scalar(scalar) if !entry => Type::Cell(scalar),
        ty => ty,
    }
}

fn source_type(ty: &Type) -> Type {
    match ty {
        Type::Cell(scalar) => Type::Scalar(*scalar),
        _ => ty.clone(),
    }
}

fn expression_type(
    mut lowered: Expression,
    expected: Option<&Type>,
    span: Span,
) -> Result<Expression, Diagnostic> {
    if expression_terminates(&lowered) {
        if let Some(expected) = expected {
            lowered.ty = return_abi(expected.clone(), false);
        }
        return Ok(lowered);
    }
    if let Some(expected @ Type::CellArray(..)) = expected {
        if expected == &lowered.ty {
            return Ok(lowered);
        }
        let mut checks = Vec::new();
        let ty = merge_shape(expected, &lowered.ty, 0, &mut checks)
            .ok_or_else(|| type_mismatch(expected, &lowered.ty, span))?;
        for (axis, length) in checks {
            lowered = expression(
                ty.clone(),
                IrExpr::CheckArrayLength {
                    array: Box::new(lowered),
                    axis,
                    length: Box::new(integer(length as i128, Scalar::Usize, span)),
                },
                span,
            );
        }
        return Ok(lowered);
    }
    require_type(expected, &source_type(&lowered.ty), span)?;
    Ok(lowered)
}

fn require_type(expected: Option<&Type>, actual: &Type, span: Span) -> Result<(), Diagnostic> {
    if let Some(expected) = expected
        && expected != actual
    {
        let mut checks = Vec::new();
        if merge_shape(expected, actual, 0, &mut checks).is_none() || !checks.is_empty() {
            return Err(type_mismatch(expected, actual, span));
        }
    }
    Ok(())
}

fn type_mismatch(expected: &Type, actual: &Type, span: Span) -> Diagnostic {
    Diagnostic::new(span, format!("expected {expected}, got {actual}"))
}

/// Merge compatible dimensions and record which ones need a runtime witness.
fn merge_shape(
    expected: &Type,
    actual: &Type,
    axis: usize,
    checks: &mut Vec<(usize, usize)>,
) -> Option<Type> {
    match (expected, actual) {
        (Type::CellArray(left, wanted), Type::CellArray(right, found)) => {
            match (wanted, found) {
                (Some(a), Some(b)) if a != b => return None,
                (Some(length), None) => checks.push((axis, *length)),
                _ => (),
            }
            let element = merge_shape(left, right, axis + 1, checks)?;
            Some(Type::CellArray(Box::new(element), wanted.or(*found)))
        }
        _ if expected == actual => Some(actual.clone()),
        _ => None,
    }
}

fn cell(value: Expression, shared: bool) -> Expression {
    let span = value.span;
    match value.ty {
        Type::Cell(_) | Type::CellArray(..) | Type::CellRecord { .. } | Type::CellEnum { .. } => {
            expression(
                value.ty.clone(),
                IrExpr::CellAccess {
                    cell: Box::new(value),
                    shared,
                },
                span,
            )
        }
        Type::Scalar(scalar) => {
            expression(Type::Cell(scalar), IrExpr::CellNew(Box::new(value)), span)
        }
        _ => value,
    }
}

fn text_index(base: Expression, index: Expression, span: Span) -> Expression {
    expression(
        Type::Scalar(Scalar::Char),
        IrExpr::Primitive {
            op: ir::PrimitiveOp::TextCharAt,
            args: vec![read(base), index],
        },
        span,
    )
}

fn read(value: Expression) -> Expression {
    let span = value.span;
    match value.ty {
        Type::Cell(scalar) => expression(
            Type::Scalar(scalar),
            IrExpr::CellRead(Box::new(value)),
            span,
        ),
        _ => value,
    }
}

fn number(
    raw: &str,
    negative: bool,
    context: Option<Scalar>,
    span: Span,
) -> Result<Expression, Diagnostic> {
    let split = raw
        .find(|c: char| !c.is_ascii_digit() && c != '_')
        .unwrap_or(raw.len());
    let (digits, suffix) = raw.split_at(split);
    scalars::validate_separators(digits, span)?;
    let scalar = match suffix {
        "" => context.unwrap_or(I32),
        "u" => context
            .filter(|value| value.integer() && !value.signed())
            .unwrap_or(Scalar::Integer {
                bits: 32,
                signed: false,
            }),
        _ => supported_scalar(suffix)
            .filter(|scalar| scalar.integer())
            .ok_or_else(|| {
                Diagnostic::new(span, format!("unsupported integer suffix `{suffix}`"))
            })?,
    };
    if !scalar.integer() || negative && !scalar.signed() {
        return Err(Diagnostic::new(
            span,
            "integer literal does not fit this type",
        ));
    }
    let mut digits = digits.replace('_', "");
    if negative {
        digits.insert(0, '-');
    }
    let value: i128 = digits
        .parse()
        .map_err(|_| Diagnostic::new(span, "integer literal is too large or malformed"))?;
    if !scalar.fits(value) {
        return Err(Diagnostic::new(
            span,
            format!("integer literal is out of range for {scalar}"),
        ));
    }
    Ok(integer(value, scalar, span))
}

fn unconstrained(value: &Expr) -> bool {
    match &value.kind {
        ExprKind::Literal(Literal::Integer(raw)) => raw
            .bytes()
            .all(|byte| byte.is_ascii_digit() || byte == b'_'),
        ExprKind::Literal(Literal::Float(raw)) => !["f16", "bf16", "f32", "f64", "f128"]
            .iter()
            .any(|suffix| raw.ends_with(suffix)),
        ExprKind::Unary {
            op: UnaryOp::Neg,
            value,
        } => unconstrained(value),
        ExprKind::Binary { left, op, right } => {
            binary_op(*op).arithmetic() && unconstrained(left) && unconstrained(right)
        }
        _ => false,
    }
}

fn unconstrained_block(block: &ast::Block) -> bool {
    block
        .tail
        .as_ref()
        .is_some_and(|value| unconstrained(value))
}

fn expression(ty: Type, kind: IrExpr, span: Span) -> Expression {
    Expression { ty, kind, span }
}

fn unit(span: Span) -> Expression {
    expression(Type::Unit, IrExpr::Unit, span)
}

fn integer(value: i128, ty: Scalar, span: Span) -> Expression {
    expression(Type::Scalar(ty), IrExpr::Integer(value), span)
}

fn block_value(block: ir::Block, value: Expression, span: Span) -> Expression {
    expression(
        value.ty.clone(),
        IrExpr::BlockValue {
            block,
            value: Box::new(value),
        },
        span,
    )
}

fn binary_op(op: BinaryOp) -> Binary {
    match op {
        BinaryOp::Or => Binary::Or,
        BinaryOp::And => Binary::And,
        BinaryOp::BitOr => Binary::BitOr,
        BinaryOp::BitXor => Binary::BitXor,
        BinaryOp::BitAnd => Binary::BitAnd,
        BinaryOp::ShiftLeft => Binary::ShiftLeft,
        BinaryOp::ShiftRight => Binary::ShiftRight,
        BinaryOp::Eq => Binary::Equal,
        BinaryOp::Ne => Binary::NotEqual,
        BinaryOp::Lt => Binary::Less,
        BinaryOp::Le => Binary::LessEqual,
        BinaryOp::Gt => Binary::Greater,
        BinaryOp::Ge => Binary::GreaterEqual,
        BinaryOp::Add => Binary::Add,
        BinaryOp::Sub => Binary::Subtract,
        BinaryOp::Mul => Binary::Multiply,
        BinaryOp::Div => Binary::Divide,
        BinaryOp::Rem => Binary::Remainder,
    }
}

fn compound(op: AssignOp) -> Option<Binary> {
    Some(match op {
        AssignOp::Set => return None,
        AssignOp::Add => Binary::Add,
        AssignOp::Sub => Binary::Subtract,
        AssignOp::Mul => Binary::Multiply,
        AssignOp::Div => Binary::Divide,
        AssignOp::Rem => Binary::Remainder,
    })
}

fn binary(
    operation: Binary,
    left: Expression,
    right: Expression,
    operand: Scalar,
    span: Span,
) -> Expression {
    let left = Box::new(left);
    let right = Box::new(right);
    let (ty, kind) = if operation.arithmetic() || operation.bitwise() {
        (
            operand,
            IrExpr::CheckedBinary {
                operation,
                left,
                right,
            },
        )
    } else if operation.logical() {
        (
            Scalar::Bool,
            IrExpr::Logical {
                operation,
                left,
                right,
            },
        )
    } else {
        (
            Scalar::Bool,
            IrExpr::Compare {
                operation,
                left,
                right,
            },
        )
    };
    expression(Type::Scalar(ty), kind, span)
}

fn constant_array_length(count: &Expr) -> Option<usize> {
    match &count.kind {
        ExprKind::Literal(Literal::Integer(raw)) => {
            let literal = number(raw, false, Some(Scalar::Usize), origin()).ok()?;
            match literal {
                Expression {
                    ty: Type::Scalar(Scalar::Usize),
                    kind: IrExpr::Integer(value),
                    ..
                } => usize::try_from(value).ok(),
                _ => None,
            }
        }
        ExprKind::Binary { left, op, right } => {
            let left = constant_array_length(left)?;
            let right = constant_array_length(right)?;
            match op {
                BinaryOp::Add => left.checked_add(right),
                BinaryOp::Sub => left.checked_sub(right),
                BinaryOp::Mul => left.checked_mul(right),
                BinaryOp::Div => left.checked_div(right),
                BinaryOp::Rem => left.checked_rem(right),
                BinaryOp::BitOr => Some(left | right),
                BinaryOp::BitXor => Some(left ^ right),
                BinaryOp::BitAnd => Some(left & right),
                BinaryOp::ShiftLeft if right < usize::BITS as usize => Some(left << right),
                BinaryOp::ShiftRight if right < usize::BITS as usize => Some(left >> right),
                _ => None,
            }
        }
        _ => None,
    }
}

fn array_type(element: Type, len: Option<usize>, span: Span) -> Result<Type, Diagnostic> {
    let element = match element {
        Type::Scalar(s) => Type::Cell(s),
        t @ (Type::Cell(_)
        | Type::CellNominal(_)
        | Type::CellArray(..)
        | Type::CellRecord { .. }
        | Type::CellEnum { .. }) => t,
        _ => {
            return Err(Diagnostic::new(
                span,
                format!("unsupported array element type {element}"),
            ));
        }
    };
    Ok(Type::CellArray(Box::new(element), len))
}
