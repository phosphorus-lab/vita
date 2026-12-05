use super::{
    Checker, Tail, annotation, array_type, block_value, cell, effect_terminates, empty_block,
    expression, expression_terminates, integer, number, origin, read, require_type, return_abi,
    source_type, unconstrained, unit,
};
use super::{
    records::{Records, check_layout_growth, validation_arguments},
    scalars,
};
use crate::diagnostic::{Diagnostic, Span};
use crate::ir::{self, Binary, Expression, ExpressionKind as IrExpr, Scalar, Statement, Type};
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use vita_parser::ast::{self, Case, Expr, ExprKind, Item, Literal, Pattern};

pub(super) struct EnumDefinitions(HashMap<String, EnumDefinition>);

struct EnumDefinition {
    parameters: Vec<String>,
    variants: Vec<ast::Variant>,
}

impl EnumDefinitions {
    pub(super) fn collect(items: &[Item]) -> Result<Self, Diagnostic> {
        let span = origin();
        let mut definitions = HashMap::new();
        for item in items {
            let Item::Enum {
                name,
                generics,
                variants,
                ..
            } = item
            else {
                continue;
            };
            if super::supported_scalar(name).is_some() {
                return Err(Diagnostic::new(
                    span,
                    format!("cannot redeclare primitive type `{name}`"),
                ));
            }
            if variants.is_empty() {
                return Err(Diagnostic::new(
                    span,
                    "an enum must have at least one variant",
                ));
            }
            if generics.iter().collect::<HashSet<_>>().len() != generics.len() {
                return Err(Diagnostic::new(
                    span,
                    format!("duplicate type parameter on enum {name}"),
                ));
            }
            let mut names = HashSet::new();
            for variant in variants {
                if !names.insert(&variant.name) {
                    return Err(Diagnostic::new(
                        span,
                        format!("duplicate enum variant {name}::{}", variant.name),
                    ));
                }
            }
            let definition = EnumDefinition {
                parameters: generics.clone(),
                variants: variants.clone(),
            };
            if definitions.insert(name.clone(), definition).is_some() {
                return Err(Diagnostic::new(span, format!("duplicate enum {name}")));
            }
        }
        definitions
            .entry("Result".into())
            .or_insert_with(|| EnumDefinition {
                parameters: vec!["D".into(), "E".into()],
                variants: [("Ok", "D"), ("Err", "E")]
                    .into_iter()
                    .map(|(name, parameter)| ast::Variant {
                        name: name.into(),
                        payload: Some(ast::Type::Named {
                            path: vec![parameter.into()],
                            args: Vec::new(),
                        }),
                    })
                    .collect(),
            });
        Ok(Self(definitions))
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    pub(super) fn validate(&self, records: &Records) -> Result<(), Diagnostic> {
        let mut names: Vec<_> = self.0.keys().collect();
        names.sort_unstable();
        let span = origin();
        for name in names {
            let definition = &self.0[name];
            let arguments = validation_arguments(name, &definition.parameters);
            self.instantiate(records, name, definition, &arguments, &mut Vec::new(), span)?;
        }
        Ok(())
    }

    pub(super) fn resolve(
        &self,
        records: &Records,
        ty: &ast::Type,
        generics: &HashMap<String, Type>,
        active: &mut Vec<String>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        if let ast::Type::Named { path, args } = ty {
            if let [name] = path.as_slice()
                && args.is_empty()
                && let Some(ty) = generics.get(name)
            {
                return Ok(ty.clone());
            }
            let name = path.join("::");
            let definition = self.0.get(&name);
            if definition.is_some() || records.contains(&name) {
                let arguments = args
                    .iter()
                    .map(|arg| self.resolve(records, arg, generics, active, span))
                    .collect::<Result<Vec<_>, _>>()?;
                return if let Some(definition) = definition {
                    self.instantiate(records, &name, definition, &arguments, active, span)
                } else {
                    records.instantiate(self, &name, &arguments, active, span)
                };
            }
        }
        if let ast::Type::Array { element, len } = ty {
            let element = self.resolve(records, element, generics, active, span)?;
            return array_type(element, super::dimensions::fixed_length(len, span)?, span);
        }
        annotation(ty, span)
    }

    fn instantiate(
        &self,
        records: &Records,
        base: &str,
        definition: &EnumDefinition,
        arguments: &[Type],
        active: &mut Vec<String>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        if arguments.len() != definition.parameters.len() {
            return Err(Diagnostic::new(
                span,
                format!(
                    "enum {base} requires {} type arguments",
                    definition.parameters.len()
                ),
            ));
        }
        let name = instance_name(base, arguments);
        if let Some(ty) = records.existing_layout(&name, active) {
            return Ok(ty);
        }
        check_layout_growth(base, &name, active, span)?;
        let parameters = definition
            .parameters
            .iter()
            .cloned()
            .zip(arguments.iter().cloned())
            .collect();
        active.push(name.clone());
        let variants = definition
            .variants
            .iter()
            .map(|variant| {
                let payload = variant
                    .payload
                    .as_ref()
                    .map(|ty| self.resolve(records, ty, &parameters, active, span))
                    .transpose()?;
                if payload == Some(Type::Unit) {
                    return Err(Diagnostic::new(
                        span,
                        format!(
                            "use a payload-free variant instead of () in {base}::{}",
                            variant.name
                        ),
                    ));
                }
                Ok((variant.name.clone(), payload))
            })
            .collect::<Result<Vec<_>, _>>();
        active.pop();
        let ty = variants.map(|variants| Type::CellEnum {
            name: name.clone(),
            variants,
        });
        records.finish_layout(name, arguments, ty, active, span)
    }
}

pub(super) fn instance_name<'a>(
    base: &str,
    arguments: impl IntoIterator<Item = &'a Type>,
) -> String {
    let mut arguments = arguments.into_iter().peekable();
    if arguments.peek().is_none() {
        return base.into();
    }
    let mut name = format!("{base}<");
    for (index, argument) in arguments.enumerate() {
        if index != 0 {
            name.push_str(", ");
        }
        write!(name, "{argument}").expect("writing to a string");
    }
    name.push('>');
    name
}

fn base_name(name: &str) -> &str {
    name.split_once('<').map_or(name, |(base, _)| base)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CaseKey {
    Wildcard,
    Variant(usize),
    Literal(i128),
    Text(String),
}

type CheckedPattern<'case> = (CaseKey, Option<Expression>, Option<(&'case str, Type)>);

struct MatchCase {
    key: CaseKey,
    test: Option<Expression>,
    bindings: Vec<Option<usize>>,
    block: ir::Block,
}

struct MatchBuilder {
    source: Expression,
    result: Option<(Type, Option<usize>)>,
    cases: Vec<MatchCase>,
}

impl MatchBuilder {
    fn statement(self, checker: &mut Checker<'_, '_>, span: Span) -> Statement {
        if matches!(self.source.ty, Type::CellEnum { .. }) {
            return Statement::Match {
                value: self.source,
                arms: self
                    .cases
                    .into_iter()
                    .map(|case| ir::Arm {
                        variant: match case.key {
                            CaseKey::Variant(index) => Some(index),
                            CaseKey::Wildcard => None,
                            CaseKey::Literal(_) | CaseKey::Text(_) => {
                                unreachable!("enum case cannot be a scalar literal")
                            }
                        },
                        bindings: case.bindings,
                        body: case.block,
                    })
                    .collect(),
            };
        }

        if self.cases.len() > 32 {
            return self.flat_scalar_match(checker, span);
        }
        let mut block = empty_block();
        let scrutinee = checker.temporary(self.source.ty.clone(), false, "<matched scalar>");
        for case in self.cases.into_iter().rev() {
            if let Some(test) = case.test {
                let condition = expression(
                    Type::Scalar(Scalar::Bool),
                    IrExpr::Compare {
                        operation: Binary::Equal,
                        left: Box::new(checker.local(scrutinee, span)),
                        right: Box::new(test),
                    },
                    span,
                );
                let returns = case.block.returns && block.returns;
                block = ir::Block {
                    statements: vec![Statement::If {
                        condition,
                        then_block: case.block,
                        else_block: block,
                    }],
                    locals: Vec::new(),
                    returns,
                };
            } else {
                block = case.block;
            }
        }
        block.statements.insert(
            0,
            Statement::Initialize {
                local: scrutinee,
                value: self.source,
            },
        );
        block.locals.push(scrutinee);
        Statement::Block(block)
    }

    fn flat_scalar_match(self, checker: &mut Checker<'_, '_>, span: Span) -> Statement {
        let bool_ty = Type::Scalar(Scalar::Bool);
        let boolean = |value| expression(bool_ty.clone(), IrExpr::Boolean(value), span);
        let scrutinee = checker.temporary(self.source.ty.clone(), false, "<matched scalar>");
        let mut block = empty_block();
        block.locals.push(scrutinee);
        block.statements.push(Statement::Initialize {
            local: scrutinee,
            value: self.source,
        });
        block.returns = self.cases.iter().all(|case| case.block.returns);

        // When each branch returns or transfers control, reaching the next case is
        // enough to know all earlier comparisons failed.
        let still_searching = (!block.returns).then(|| {
            let local = checker.temporary(bool_ty.clone(), true, "<searching match>");
            block.locals.push(local);
            block.statements.push(Statement::Initialize {
                local,
                value: boolean(true),
            });
            local
        });
        for mut case in self.cases {
            let comparison = case.test.map(|test| {
                expression(
                    bool_ty.clone(),
                    IrExpr::Compare {
                        operation: Binary::Equal,
                        left: Box::new(checker.local(scrutinee, span)),
                        right: Box::new(test),
                    },
                    span,
                )
            });
            let condition = match (still_searching, comparison) {
                (Some(flag), comparison) => {
                    if !case.block.returns {
                        case.block.statements.insert(
                            0,
                            Statement::Assign {
                                local: flag,
                                value: boolean(false),
                            },
                        );
                    }
                    let search = checker.local(flag, span);
                    if let Some(comparison) = comparison {
                        expression(
                            bool_ty.clone(),
                            IrExpr::Logical {
                                operation: Binary::And,
                                left: Box::new(search),
                                right: Box::new(comparison),
                            },
                            span,
                        )
                    } else {
                        search
                    }
                }
                (None, Some(comparison)) => comparison,
                (None, None) => {
                    block.statements.push(Statement::Block(case.block));
                    break;
                }
            };
            block.statements.push(Statement::If {
                condition,
                then_block: case.block,
                else_block: empty_block(),
            });
        }
        Statement::Block(block)
    }
}

impl Checker<'_, '_> {
    pub(super) fn enum_variant(
        &mut self,
        path: &[String],
        args: &[Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        let Some((variant_name, parent)) = path.split_last() else {
            return Ok(None);
        };
        let base = parent.join("::");
        let Some(definition) = self.compiler.enums.0.get(&base) else {
            return Ok(None);
        };
        let ty = if let Some(ty @ Type::CellEnum { name, .. }) = expected
            && base_name(name) == base
        {
            ty.clone()
        } else if definition.parameters.is_empty() {
            self.compiler.enums.instantiate(
                &self.compiler.records,
                &base,
                definition,
                &[],
                &mut Vec::new(),
                span,
            )?
        } else {
            return Err(Diagnostic::new(
                span,
                format!("{base}::{variant_name} needs an explicit {base} type context"),
            ));
        };
        let Type::CellEnum { variants, .. } = &ty else {
            unreachable!();
        };
        let Some((variant, (_, fields))) = variants
            .iter()
            .enumerate()
            .find(|(_, (name, _))| name == variant_name)
        else {
            return Err(Diagnostic::new(
                span,
                format!("unknown enum variant {base}::{variant_name}"),
            ));
        };
        let arity = usize::from(fields.is_some());
        if arity != args.len() {
            return Err(Diagnostic::new(
                span,
                format!("{base}::{variant_name} takes {arity} payload values"),
            ));
        }
        let mut entries = vec![cell(integer(variant as i128, Scalar::Usize, span), false)];
        if let (Some(payload), [argument]) = (fields, args) {
            entries.push(cell(self.expr(argument, Some(payload))?, false));
        }
        Ok(Some(expression(ty, IrExpr::CellRecordNew(entries), span)))
    }

    pub(super) fn match_value(
        &mut self,
        source: &Expr,
        cases: &[Case],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let source = read(self.expr(source, None)?);
        if expression_terminates(&source) {
            return Ok(source);
        }
        let builder = self.match_cases(source, cases, true, expected, span)?;
        let result = builder.result.as_ref().and_then(|(_, result)| *result);
        let value = result.map_or_else(|| unit(span), |local| self.local(local, span));
        let statement = builder.statement(self, span);
        let block = ir::Block {
            returns: effect_terminates(&statement),
            statements: vec![statement],
            locals: result.into_iter().collect(),
        };
        Ok(block_value(block, value, span))
    }

    pub(super) fn match_statement(
        &mut self,
        source: &Expr,
        cases: &[Case],
        span: Span,
    ) -> Result<Statement, Diagnostic> {
        let source = read(self.expr(source, None)?);
        if expression_terminates(&source) {
            return Ok(Statement::Evaluate(source));
        }
        Ok(self
            .match_cases(source, cases, false, None, span)?
            .statement(self, span))
    }

    // If each arm constructs the same generic enum, its payloads can jointly
    // supply the missing type arguments, e.g. matching and forwarding a Result.
    fn infer_enum_result(
        &mut self,
        source: &Type,
        cases: &[Case],
        span: Span,
    ) -> Result<Option<Type>, Diagnostic> {
        // Result-free blocks may return directly from the function. The full
        // match check still rejects any such arm that falls through with unit.
        let mut cases = cases.iter().filter(
            |case| !matches!(&case.body.kind, ExprKind::Block(block) if block.tail.is_none()),
        );
        let Some(first) = cases.next() else {
            return Ok(None);
        };
        let Some((parent, _, _)) = Self::constructor_payload(&first.body) else {
            return Ok(None);
        };
        let base = parent.join("::");
        let Some(definition) = self.compiler.enums.0.get(&base) else {
            return Ok(None);
        };
        if definition.parameters.is_empty() {
            return Ok(None);
        }
        let mut samples: Vec<Option<(&Case, &Expr)>> = vec![None; definition.parameters.len()];
        for case in std::iter::once(first).chain(cases) {
            let Some((parent, variant, argument)) = Self::constructor_payload(&case.body) else {
                return Ok(None);
            };
            if parent.join("::") != base {
                return Ok(None);
            }
            let Some(ast::Type::Named { path, args }) = definition
                .variants
                .iter()
                .find(|candidate| candidate.name == variant)
                .and_then(|variant| variant.payload.as_ref())
            else {
                return Ok(None);
            };
            let [parameter] = path.as_slice() else {
                return Ok(None);
            };
            if !args.is_empty() {
                return Ok(None);
            }
            let Some(slot) = definition
                .parameters
                .iter()
                .position(|name| name == parameter)
            else {
                return Ok(None);
            };
            if samples[slot].is_none_or(|(_, old)| unconstrained(old) && !unconstrained(argument)) {
                samples[slot] = Some((case, argument));
            }
        }
        let Some(samples): Option<Vec<_>> = samples.into_iter().collect() else {
            return Ok(None);
        };
        let mut arguments = Vec::new();
        for (case, argument) in samples {
            let (_, _, binding) =
                self.match_pattern(&case.pattern, source, self.span(&case.body))?;
            self.scopes.push(HashMap::new());
            if let Some((name, ty)) = binding {
                self.bind_payload(name, ty, self.span(&case.body))?;
            }
            let argument = self.expr(argument, None)?;
            self.scopes.pop();
            arguments.push(source_type(&argument.ty));
        }
        let definition = &self.compiler.enums.0[&base];
        self.compiler
            .enums
            .instantiate(
                &self.compiler.records,
                &base,
                definition,
                &arguments,
                &mut Vec::new(),
                span,
            )
            .map(Some)
    }

    fn constructor_payload(body: &Expr) -> Option<(&[String], &str, &Expr)> {
        let ExprKind::Call { callee, args } = &body.kind else {
            return None;
        };
        let ExprKind::Name(path) = &callee.kind else {
            return None;
        };
        let (variant, parent) = path.split_last()?;
        let [argument] = args.as_slice() else {
            return None;
        };
        (!parent.is_empty()).then_some((parent, variant, argument))
    }

    pub(super) fn probe_pattern(&mut self, pattern: &Pattern, source: &Type) {
        if let Ok((_, _, Some((name, ty)))) = self.match_pattern(pattern, source, origin()) {
            let _ = self.bind_payload(name, ty, origin());
        }
    }

    fn bind_payload(&mut self, name: &str, ty: Type, span: Span) -> Result<usize, Diagnostic> {
        let ty = match ty {
            Type::Scalar(scalar) => Type::Cell(scalar),
            compound => compound,
        };
        self.declare(name, ty, span)
    }

    fn match_cases(
        &mut self,
        source: Expression,
        cases: &[Case],
        needs_value: bool,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<MatchBuilder, Diagnostic> {
        let required = match &source.ty {
            Type::CellEnum { variants, .. } => Some(variants.len()),
            Type::Scalar(Scalar::Bool) => Some(2),
            Type::Scalar(_) => None,
            _ => {
                return Err(Diagnostic::new(
                    span,
                    "match currently requires an enum or scalar value",
                ));
            }
        };
        let inferred = if needs_value && expected.is_none() {
            self.infer_enum_result(&source.ty, cases, span)?
        } else {
            None
        };
        let expected = expected.or(inferred.as_ref());
        let mut output = Vec::new();
        let mut seen = HashSet::new();
        let mut result: Option<(Type, Option<usize>)> = None;
        let mut has_wildcard = false;

        for case in cases {
            let case_span = self.span(&case.body);
            self.scopes.push(HashMap::new());
            let (key, test, binding) = self.match_pattern(&case.pattern, &source.ty, case_span)?;
            let mut block = empty_block();
            let bindings = if let Some((name, payload)) = binding {
                let local = self.bind_payload(name, payload, case_span)?;
                if let Pattern::Variant {
                    payload_span: Some(span),
                    ..
                } = &case.pattern
                {
                    self.hover_local(*span, local);
                }
                vec![Some(local)]
            } else {
                Vec::new()
            };

            if needs_value {
                let expected = expected
                    .cloned()
                    .or_else(|| result.as_ref().map(|(ty, _)| ty.clone()));
                let value = cell(self.expr(&case.body, expected.as_ref())?, false);
                if expression_terminates(&value) {
                    block.returns = true;
                    block.statements.push(Statement::Evaluate(value));
                } else {
                    if !matches!(
                        value.ty,
                        Type::Unit
                            | Type::Cell(_)
                            | Type::CellEnum { .. }
                            | Type::CellArray(..)
                            | Type::CellRecord { .. }
                    ) {
                        return Err(Diagnostic::new(
                            case_span,
                            "unsupported result type in match expression",
                        ));
                    }
                    let (_, local) = result.get_or_insert_with(|| {
                        let ty = expected
                            .as_ref()
                            .filter(|ty| ty.dynamic_shape_depth() > 0)
                            .cloned()
                            .unwrap_or_else(|| source_type(&value.ty));
                        let local = (ty != Type::Unit).then(|| {
                            self.temporary(return_abi(ty.clone(), false), true, "<match result>")
                        });
                        (ty, local)
                    });
                    block.statements.push(if let Some(local) = local {
                        Statement::Initialize {
                            local: *local,
                            value,
                        }
                    } else {
                        Statement::Evaluate(value)
                    });
                }
            } else if let ExprKind::Block(body) = &case.body.kind {
                let lowered = self.block_contents(body, Tail::Discard)?;
                block.returns = lowered.returns;
                block.statements.extend(lowered.statements);
            } else {
                let statement = self.evaluate(&case.body)?;
                block.returns = effect_terminates(&statement);
                block.statements.push(statement);
            }
            block
                .locals
                .extend(self.scopes.pop().unwrap().into_values());
            block.locals.sort_unstable();

            // Legacy enum Match emits a switch, so retain each discriminator's first arm.
            if !has_wildcard && seen.insert(key.clone()) {
                has_wildcard = key == CaseKey::Wildcard;
                output.push(MatchCase {
                    key,
                    test,
                    bindings,
                    block,
                });
            }
        }

        if !has_wildcard {
            let exhaustive = required == Some(seen.len());
            let effect_only = result.as_ref().is_some_and(|(ty, _)| *ty == Type::Unit);
            if needs_value && !exhaustive && !effect_only {
                return Err(Diagnostic::new(
                    span,
                    "a match expression must cover every possible input",
                ));
            }
            if !exhaustive {
                output.push(MatchCase {
                    key: CaseKey::Wildcard,
                    test: None,
                    bindings: Vec::new(),
                    block: empty_block(),
                });
            } else if matches!(source.ty, Type::Scalar(_)) {
                // With every scalar case covered, the last arm acts as the fallback.
                output.last_mut().expect("scalar match has cases").test = None;
            }
        }
        Ok(MatchBuilder {
            source,
            result,
            cases: output,
        })
    }

    fn match_pattern<'case>(
        &self,
        pattern: &'case Pattern,
        source: &Type,
        span: Span,
    ) -> Result<CheckedPattern<'case>, Diagnostic> {
        match pattern {
            Pattern::Wildcard => Ok((CaseKey::Wildcard, None, None)),
            Pattern::Literal(literal) => {
                let scalar = source.scalar().ok_or_else(|| {
                    Diagnostic::new(span, "a literal case requires a scalar match value")
                })?;
                let (key, test) = match literal {
                    Literal::Bool(value) if scalar == Scalar::Bool => (
                        CaseKey::Literal(i128::from(*value)),
                        expression(source.clone(), IrExpr::Boolean(*value), span),
                    ),
                    Literal::Integer(raw) => {
                        let digits = raw.strip_prefix('-');
                        let test =
                            number(digits.unwrap_or(raw), digits.is_some(), Some(scalar), span)?;
                        require_type(Some(source), &test.ty, span)?;
                        let IrExpr::Integer(value) = test.kind else {
                            unreachable!()
                        };
                        (CaseKey::Literal(value), test)
                    }
                    Literal::Float(raw) if scalar.floating() => {
                        let test = scalars::float(raw, Some(scalar), span)?;
                        require_type(Some(source), &test.ty, span)?;
                        let IrExpr::Integer(bits) = test.kind else {
                            unreachable!()
                        };
                        let sign = 1u128 << (scalar.bits() - 1);
                        let normalized = if bits as u128 == sign { 0 } else { bits };
                        (CaseKey::Literal(normalized), test)
                    }
                    Literal::Char(value) if scalar == Scalar::Char => {
                        let bits = i128::from(u32::from(*value));
                        (
                            CaseKey::Literal(bits),
                            expression(source.clone(), IrExpr::Integer(bits), span),
                        )
                    }
                    Literal::String(value) if scalar == Scalar::Str => (
                        CaseKey::Text(value.clone()),
                        expression(source.clone(), IrExpr::Text(value.clone()), span),
                    ),
                    _ => {
                        return Err(Diagnostic::new(
                            span,
                            "literal case does not match the source type",
                        ));
                    }
                };
                Ok((key, Some(test), None))
            }
            Pattern::Variant { path, payload, .. } => {
                let Type::CellEnum { name, variants } = source else {
                    return Err(Diagnostic::new(
                        span,
                        "a qualified variant pattern requires an enum match value",
                    ));
                };
                let (variant_name, parent) = path.split_last().expect("nonempty variant path");
                if parent.join("::") != base_name(name) {
                    return Err(Diagnostic::new(
                        span,
                        format!("case {} is not a variant of {name}", path.join("::")),
                    ));
                }
                let Some((index, (_, fields))) = variants
                    .iter()
                    .enumerate()
                    .find(|(_, (name, _))| name == variant_name)
                else {
                    return Err(Diagnostic::new(
                        span,
                        format!("unknown enum variant {}", path.join("::")),
                    ));
                };
                let binding = match (payload.as_deref(), fields) {
                    (None, None) => None,
                    (Some(binding), Some(ty)) => Some((binding, ty.clone())),
                    _ => {
                        return Err(Diagnostic::new(
                            span,
                            format!("wrong payload binding for {}", path.join("::")),
                        ));
                    }
                };
                Ok((CaseKey::Variant(index), None, binding))
            }
        }
    }
}
