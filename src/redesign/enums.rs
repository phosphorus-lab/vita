use super::{
    Checker, MethodReceiver, Tail, annotation, array_type, block_value, cell, effect_terminates,
    empty_block, expression, expression_terminates, integer, number, origin, read, require_type,
    return_abi, source_type, unconstrained, unit,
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
                        payloads: vec![ast::Type::Named {
                            path: vec![parameter.into()],
                            args: Vec::new(),
                        }],
                    })
                    .collect(),
            });
        Ok(Self(definitions))
    }

    /// The loader prefixes module-local names. Select the same nominal Result
    /// that an explicit Result::Ok or Result::Err would select in that module.
    pub(super) fn result_shorthand(&self, name: &str) -> Option<[String; 2]> {
        let (prefix, variant) = name
            .rsplit_once('.')
            .map_or((None, name), |(p, v)| (Some(p), v));
        if !ast::is_result_variant(variant) {
            return None;
        }
        let result = prefix
            .map(|p| format!("{p}.Result"))
            .filter(|local| self.contains(local))
            .unwrap_or_else(|| "Result".into());
        Some([result, variant.into()])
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
                let mut payloads = Vec::new();
                for ty in &variant.payloads {
                    let ty = self.resolve(records, ty, &parameters, active, span)?;
                    if ty == Type::Unit {
                        return Err(Diagnostic::new(
                            span,
                            format!(
                                "use a payload-free variant instead of () in {base}::{}",
                                variant.name
                            ),
                        ));
                    }
                    payloads.push(ty);
                }
                // Checked IR keeps its existing enum tag and payload cell ABI.
                // Multiple positions share a private record inside that payload cell.
                let payload = match payloads.len() {
                    0 => None,
                    1 => payloads.pop(),
                    _ => Some(Type::CellRecord {
                        name: "#enum-payload".into(),
                        fields: payloads
                            .into_iter()
                            .enumerate()
                            .map(|(i, ty)| (i.to_string(), return_abi(ty, false)))
                            .collect(),
                    }),
                };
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

type MatchResult = Option<(Type, Option<usize>)>;

#[derive(Clone, PartialEq, Eq)]
struct PayloadBinding<'a> {
    name: &'a str,
    ty: Type,
    position: usize,
    packed: Option<Type>,
}

fn payload_fields(ty: &Type) -> Option<&[(String, Type)]> {
    match ty {
        Type::CellRecord { name, fields } if name == "#enum-payload" => Some(fields),
        _ => None,
    }
}

type CheckedPattern<'case> = (CaseKey, Option<Expression>, Vec<PayloadBinding<'case>>);

fn match_domain_size(source: &Type) -> Option<usize> {
    match source {
        Type::CellEnum { variants, .. } => Some(variants.len()),
        Type::Scalar(Scalar::Bool) => Some(2),
        Type::Scalar(Scalar::Char) => Some(0x110000 - 0x800),
        Type::Scalar(scalar) if scalar.integer() => 1usize.checked_shl(scalar.bits()),
        _ => None,
    }
}

fn covers_product(
    sources: &[Type],
    rows: &[Vec<HashSet<CaseKey>>],
    span: Span,
) -> Result<bool, Diagnostic> {
    const MAX_PATTERN_CHECKS: usize = 1_000_000;
    let mut remaining = MAX_PATTERN_CHECKS;
    let mut pending = vec![(0, (0..rows.len()).collect::<Vec<_>>())];
    let mut visited = HashSet::new();
    while let Some((column, active)) = pending.pop() {
        if active.is_empty() {
            return Ok(false);
        }
        remaining = remaining
            .checked_sub(active.len().saturating_mul(sources.len() - column))
            .ok_or_else(|| {
                Diagnostic::new(
                    span,
                    "match coverage analysis exceeded its complexity limit",
                )
            })?;
        if active.iter().any(|&row| {
            rows[row][column..]
                .iter()
                .all(|keys| keys.contains(&CaseKey::Wildcard))
        }) {
            continue;
        }
        if !visited.insert((column, active.clone())) {
            continue;
        }
        let mut keys = HashSet::new();
        let mut wildcard_rows = Vec::new();
        for &row in &active {
            let alternatives = &rows[row][column];
            if alternatives.contains(&CaseKey::Wildcard) {
                wildcard_rows.push(row);
            } else {
                keys.extend(alternatives);
            }
        }
        // All values that don't appear in this column leave only wildcard rows.
        if match_domain_size(&sources[column]) != Some(keys.len()) {
            if wildcard_rows.is_empty() {
                return Ok(false);
            }
            pending.push((column + 1, wildcard_rows));
        }
        remaining = remaining
            .checked_sub(active.len().saturating_mul(keys.len()))
            .ok_or_else(|| {
                Diagnostic::new(
                    span,
                    "match coverage analysis exceeded its complexity limit",
                )
            })?;
        for key in keys {
            let matching = active.iter().copied().filter(|&row| {
                let alternatives = &rows[row][column];
                alternatives.contains(key) || alternatives.contains(&CaseKey::Wildcard)
            });
            pending.push((column + 1, matching.collect()));
        }
    }
    Ok(true)
}

fn join_match_tests(tests: &[Expression], operation: Binary, span: Span) -> Option<Expression> {
    match tests {
        [] => None,
        [test] => Some(test.clone()),
        _ => {
            let (left, right) = tests.split_at(tests.len() / 2);
            Some(expression(
                Type::Scalar(Scalar::Bool),
                IrExpr::Logical {
                    operation,
                    left: Box::new(join_match_tests(left, operation, span).unwrap()),
                    right: Box::new(join_match_tests(right, operation, span).unwrap()),
                },
                span,
            ))
        }
    }
}

fn match_equal(left: Expression, right: Expression, span: Span) -> Expression {
    expression(
        Type::Scalar(Scalar::Bool),
        IrExpr::Compare {
            operation: Binary::Equal,
            left: Box::new(left),
            right: Box::new(right),
        },
        span,
    )
}

fn flat_match_dispatch(
    checker: &mut Checker<'_, '_>,
    mut prelude: ir::Block,
    arms: Vec<(Option<Expression>, ir::Block)>,
    exhaustive: bool,
    span: Span,
) -> ir::Block {
    prelude.returns = exhaustive && arms.iter().all(|(_, arm)| arm.returns);
    // Flatten the dispatch so a long list of arms does not nest IR blocks.
    let bool_ty = Type::Scalar(Scalar::Bool);
    let boolean = |value| expression(bool_ty.clone(), IrExpr::Boolean(value), span);
    let searching = (!prelude.returns).then(|| {
        let local = checker.temporary(bool_ty.clone(), true, "<searching match>");
        prelude.locals.push(local);
        prelude.statements.push(Statement::Initialize {
            local,
            value: boolean(true),
        });
        local
    });
    let last = arms.len().saturating_sub(1);
    for (index, (mut test, mut arm)) in arms.into_iter().enumerate() {
        if exhaustive && index == last {
            test = None;
        }
        if let Some(flag) = searching {
            if index != last && !arm.returns {
                arm.statements.insert(
                    0,
                    Statement::Assign {
                        local: flag,
                        value: boolean(false),
                    },
                );
            }
            let search = checker.local(flag, span);
            test = Some(match test {
                Some(test) => expression(
                    bool_ty.clone(),
                    IrExpr::Logical {
                        operation: Binary::And,
                        left: Box::new(search),
                        right: Box::new(test),
                    },
                    span,
                ),
                None => search,
            });
        }
        if let Some(condition) = test {
            prelude.statements.push(Statement::If {
                condition,
                then_block: arm,
                else_block: empty_block(),
            });
        } else {
            prelude.statements.push(Statement::Block(arm));
        }
    }
    prelude
}

struct MatchCase {
    key: CaseKey,
    test: Option<Expression>,
    bindings: Vec<Option<usize>>,
    block: ir::Block,
}

struct MatchBuilder {
    source: Expression,
    result: MatchResult,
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
        let scrutinee = checker.temporary(self.source.ty.clone(), false, "<matched scalar>");
        let mut block = empty_block();
        block.locals.push(scrutinee);
        block.statements.push(Statement::Initialize {
            local: scrutinee,
            value: self.source,
        });
        let arms = self
            .cases
            .into_iter()
            .map(|case| {
                let comparison = case
                    .test
                    .map(|test| match_equal(checker.local(scrutinee, span), test, span));
                (comparison, case.block)
            })
            .collect();
        Statement::Block(flat_match_dispatch(checker, block, arms, true, span))
    }
}

impl Checker<'_, '_> {
    pub(super) fn result_method(
        &mut self,
        receiver: MethodReceiver,
        name: &str,
        arguments: &[Expr],
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let arity = usize::from(name == "unwrap_or");
        if receiver.shared || arguments.len() != arity {
            return Err(Diagnostic::new(
                span,
                format!("Result.{name}() takes {arity} arguments and needs no shared access"),
            ));
        }
        let Type::CellEnum { variants, .. } = &receiver.ty else {
            unreachable!()
        };
        let [(ok, Some(payload)), (err, Some(_))] = variants.as_slice() else {
            return Err(Diagnostic::new(
                span,
                format!("Result.{name} requires Ok(T) and Err(E) variants"),
            ));
        };
        if ok != "Ok" || err != "Err" {
            return Err(Diagnostic::new(
                span,
                format!("Result.{name} requires Ok(T) followed by Err(E)"),
            ));
        }
        let payload = self
            .compiler
            .records
            .expand_edge(payload)
            .unwrap_or_else(|| payload.clone());
        let source = self.read_receiver(receiver, span);
        if name == "unwrap" {
            return Ok(expression(
                return_abi(payload, false),
                IrExpr::UnwrapResult(Box::new(source)),
                span,
            ));
        }
        let tag = |source| {
            expression(
                Type::Cell(Scalar::Usize),
                IrExpr::CellRecordField {
                    receiver: Box::new(source),
                    field: 0,
                },
                span,
            )
        };
        let is_tag = |source, ordinal| {
            match_equal(
                read(tag(source)),
                integer(ordinal, Scalar::Usize, span),
                span,
            )
        };
        let [fallback] = arguments else {
            return Ok(is_tag(source, i128::from(name == "is_err")));
        };

        // Arguments are evaluated before invoking the method, including on Ok.
        let fallback = self.expr(fallback, Some(&source_type(&payload)))?;
        let result = self.temporary(source.ty.clone(), false, "<result receiver>");
        let mut block = empty_block();
        block.locals.push(result);
        block.statements.push(Statement::Initialize {
            local: result,
            value: source,
        });
        if expression_terminates(&fallback) {
            block.returns = true;
            block.statements.push(Statement::Evaluate(fallback));
            return Ok(block_value(block, unit(span), span));
        }
        let fallback = cell(fallback, false);
        let payload = return_abi(payload, false);
        let alternative = self.temporary(fallback.ty.clone(), false, "<result fallback>");
        block.locals.push(alternative);
        block.statements.push(Statement::Initialize {
            local: alternative,
            value: fallback,
        });
        let selected = expression(
            payload.clone(),
            IrExpr::IfValue {
                condition: Box::new(is_tag(self.local(result, span), 0)),
                then_block: empty_block(),
                then_value: Box::new(self.match_field(result, 1, payload, span)),
                else_block: empty_block(),
                else_value: Box::new(self.local(alternative, span)),
            },
            span,
        );
        Ok(block_value(block, selected, span))
    }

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
        let packed = fields.as_ref().and_then(payload_fields);
        let arity = packed.map_or(usize::from(fields.is_some()), <[_]>::len);
        if arity != args.len() {
            return Err(Diagnostic::new(
                span,
                format!("{base}::{variant_name} takes {arity} payload values"),
            ));
        }
        let mut entries = vec![cell(integer(variant as i128, Scalar::Usize, span), false)];
        if let Some(packed) = packed {
            let values = args
                .iter()
                .zip(packed)
                .map(|(argument, (_, ty))| {
                    self.expr(argument, Some(&source_type(ty)))
                        .map(|value| cell(value, false))
                })
                .collect::<Result<Vec<_>, _>>()?;
            entries.push(expression(
                fields.clone().unwrap(),
                IrExpr::CellRecordNew(values),
                span,
            ));
        } else if let (Some(payload), [argument]) = (fields, args) {
            entries.push(cell(self.expr(argument, Some(payload))?, false));
        }
        Ok(Some(expression(ty, IrExpr::CellRecordNew(entries), span)))
    }

    pub(super) fn match_value(
        &mut self,
        subjects: &[Expr],
        cases: &[Case],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Expression, Diagnostic> {
        let (statement, result) = self.lower_match(subjects, cases, true, expected, span)?;
        let result = result.and_then(|(_, local)| local);
        let value = result.map_or_else(|| unit(span), |local| self.local(local, span));
        let block = ir::Block {
            returns: effect_terminates(&statement),
            statements: vec![statement],
            locals: result.into_iter().collect(),
        };
        Ok(block_value(block, value, span))
    }

    pub(super) fn match_statement(
        &mut self,
        subjects: &[Expr],
        cases: &[Case],
        span: Span,
    ) -> Result<Statement, Diagnostic> {
        self.lower_match(subjects, cases, false, None, span)
            .map(|(statement, _)| statement)
    }

    fn lower_match(
        &mut self,
        subjects: &[Expr],
        cases: &[Case],
        needs_value: bool,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<(Statement, MatchResult), Diagnostic> {
        for case in cases {
            if case.patterns.len() != subjects.len() {
                return Err(Diagnostic::new(
                    self.span(&case.body),
                    format!(
                        "match arm has {} patterns for {} subjects",
                        case.patterns.len(),
                        subjects.len()
                    ),
                ));
            }
        }
        if let [subject] = subjects
            && cases.iter().all(|case| matches!(
                case.patterns[0].as_slice(),
                [pattern] if !matches!(pattern, Pattern::Variant { bindings, .. } if bindings.len() > 1)
            ))
        {
            let source = read(self.expr(subject, None)?);
            if expression_terminates(&source) {
                return Ok((Statement::Evaluate(source), None));
            }
            let builder = self.match_cases(source, cases, needs_value, expected, span)?;
            let result = builder.result.clone();
            return Ok((builder.statement(self, span), result));
        }
        self.match_product(subjects, cases, needs_value, expected, span)
    }

    fn match_product(
        &mut self,
        subjects: &[Expr],
        cases: &[Case],
        needs_value: bool,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<(Statement, MatchResult), Diagnostic> {
        let mut prelude = empty_block();
        let mut sources = Vec::new();
        let mut subject_locals = Vec::new();
        for subject in subjects {
            let value = read(self.expr(subject, None)?);
            if expression_terminates(&value) {
                prelude.statements.push(Statement::Evaluate(value));
                prelude.returns = true;
                return Ok((Statement::Block(prelude), None));
            }
            if !matches!(value.ty, Type::Scalar(_) | Type::CellEnum { .. }) {
                return Err(Diagnostic::new(
                    self.span(subject),
                    "match currently requires an enum or scalar value",
                ));
            }
            let local = self.temporary(value.ty.clone(), false, "<match subject>");
            sources.push(value.ty.clone());
            subject_locals.push(local);
            prelude.locals.push(local);
            prelude
                .statements
                .push(Statement::Initialize { local, value });
        }
        let inferred = if needs_value && expected.is_none() {
            self.infer_enum_result(&sources, cases, span)?
        } else {
            None
        };
        let expected = expected.or(inferred.as_ref());
        let mut result = None;
        let mut rows = Vec::new();
        let mut arms = Vec::new();
        let mut caught_all = false;
        for case in cases {
            let case_span = self.span(&case.body);
            self.scopes.push(HashMap::new());
            let mut arm = empty_block();
            let mut tests = Vec::new();
            let mut row = Vec::new();
            for ((column, ty), &subject) in case.patterns.iter().zip(&sources).zip(&subject_locals)
            {
                let (keys, test) = self.match_column(column, ty, subject, case_span, &mut arm)?;
                row.push(keys);
                tests.extend(test);
            }
            self.match_arm_body(
                case,
                needs_value,
                expected,
                case_span,
                &mut result,
                &mut arm,
            )?;
            arm.locals.extend(self.scopes.pop().unwrap().into_values());
            arm.locals.sort_unstable();
            if !caught_all {
                let test = join_match_tests(&tests, Binary::And, case_span);
                caught_all = test.is_none();
                rows.push(row);
                arms.push((test, arm));
            }
        }
        let effect_only = result.as_ref().is_some_and(|(ty, _)| *ty == Type::Unit);
        let requires_coverage = needs_value && !effect_only;
        let arms_return = arms.iter().all(|(_, arm)| arm.returns);
        let exhaustive = caught_all
            || ((requires_coverage || arms_return) && covers_product(&sources, &rows, span)?);
        if requires_coverage && !exhaustive {
            return Err(Diagnostic::new(
                span,
                "a match expression must cover every possible input",
            ));
        }
        let block = flat_match_dispatch(self, prelude, arms, exhaustive, span);
        Ok((Statement::Block(block), result))
    }

    fn match_column(
        &mut self,
        column: &[Pattern],
        ty: &Type,
        subject: usize,
        span: Span,
        arm: &mut ir::Block,
    ) -> Result<(HashSet<CaseKey>, Option<Expression>), Diagnostic> {
        let mut keys = HashSet::new();
        let mut tests = Vec::new();
        let mut payload = Vec::new();
        for (index, pattern) in column.iter().enumerate() {
            let (key, literal, binding) = self.match_pattern(pattern, ty, span)?;
            if index == 0 {
                payload = binding;
            } else if payload != binding {
                return Err(Diagnostic::new(
                    span,
                    "OR pattern alternatives must bind the same name and payload type",
                ));
            }
            if keys.insert(key.clone()) {
                let operands = match key {
                    CaseKey::Wildcard => None,
                    CaseKey::Variant(index) => Some((
                        read(self.match_field(subject, 0, Type::Cell(Scalar::Usize), span)),
                        integer(index as i128, Scalar::Usize, span),
                    )),
                    _ => literal.map(|test| (self.local(subject, span), test)),
                };
                if let Some((left, right)) = operands {
                    tests.push(match_equal(left, right, span));
                }
            }
        }
        for binding in payload {
            let local = self.bind_payload(binding.name, binding.ty, span)?;
            for alternative in column {
                if let Pattern::Variant { bindings, .. } = alternative {
                    self.hover_local(bindings[binding.position].1, local);
                }
            }
            let ty = self.locals[local].ty.clone();
            let value = if let Some(packed) = binding.packed {
                expression(
                    ty,
                    IrExpr::CellRecordField {
                        receiver: Box::new(self.match_field(subject, 1, packed, span)),
                        field: binding.position,
                    },
                    span,
                )
            } else {
                self.match_field(subject, 1, ty, span)
            };
            arm.statements.push(Statement::Initialize { local, value });
        }
        let test = if keys.contains(&CaseKey::Wildcard) {
            None
        } else {
            join_match_tests(&tests, Binary::Or, span)
        };
        Ok((keys, test))
    }

    fn match_field(&self, subject: usize, field: usize, ty: Type, span: Span) -> Expression {
        expression(
            ty,
            IrExpr::CellRecordField {
                receiver: Box::new(self.local(subject, span)),
                field,
            },
            span,
        )
    }

    // If each arm constructs the same generic enum, its payloads can jointly
    // supply the missing type arguments, e.g. matching and forwarding a Result.
    fn infer_enum_result(
        &mut self,
        sources: &[Type],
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
        let Some((base, _, _)) = self.constructor_payload(first) else {
            return Ok(None);
        };
        let Some(definition) = self.compiler.enums.0.get(&base) else {
            return Ok(None);
        };
        if definition.parameters.is_empty() {
            return Ok(None);
        }
        let mut samples: Vec<Option<(&Case, &Expr)>> = vec![None; definition.parameters.len()];
        for case in std::iter::once(first).chain(cases) {
            let Some((parent, variant, argument)) = self.constructor_payload(case) else {
                return Ok(None);
            };
            if parent != base {
                return Ok(None);
            }
            let Some(ast::Type::Named { path, args }) = definition
                .variants
                .iter()
                .find(|candidate| candidate.name == variant)
                .and_then(|variant| match variant.payloads.as_slice() {
                    [payload] => Some(payload),
                    _ => None,
                })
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
            let case_span = self.span(&case.body);
            self.scopes.push(HashMap::new());
            for (column, source) in case.patterns.iter().zip(sources) {
                let (_, _, binding) = self.match_pattern(&column[0], source, case_span)?;
                for binding in binding {
                    self.bind_payload(binding.name, binding.ty, case_span)?;
                }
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

    fn constructor_payload<'a>(&self, case: &'a Case) -> Option<(String, String, &'a Expr)> {
        let ExprKind::Call { callee, args } = &case.body.kind else {
            return None;
        };
        let ExprKind::Name(path) = &callee.kind else {
            return None;
        };
        let (variant, parent) = path.split_last()?;
        let [argument] = args.as_slice() else {
            return None;
        };
        if !parent.is_empty() {
            return Some((parent.join("::"), variant.clone(), argument));
        }
        let [base, short] = self.compiler.enums.result_shorthand(variant)?;
        if self.compiler.names.contains_key(variant)
            || self.scopes.iter().any(|scope| scope.contains_key(variant))
            || case.patterns.iter().flatten().any(|pattern| {
                matches!(pattern, Pattern::Variant { bindings, .. } if bindings.iter().any(|(name, _)| name == variant))
            })
        {
            return None;
        }
        Some((base, short, argument))
    }

    pub(super) fn probe_pattern(&mut self, pattern: &Pattern, source: &Type) {
        if let Ok((_, _, bindings)) = self.match_pattern(pattern, source, origin()) {
            for binding in bindings {
                let _ = self.bind_payload(binding.name, binding.ty, origin());
            }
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
        if !matches!(source.ty, Type::Scalar(_) | Type::CellEnum { .. }) {
            return Err(Diagnostic::new(
                span,
                "match currently requires an enum or scalar value",
            ));
        }
        let required = match_domain_size(&source.ty);
        let inferred = if needs_value && expected.is_none() {
            self.infer_enum_result(std::slice::from_ref(&source.ty), cases, span)?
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
            let (key, test, binding) =
                self.match_pattern(&case.patterns[0][0], &source.ty, case_span)?;
            let mut block = empty_block();
            let bindings = if let [binding] = binding.as_slice() {
                let local = self.bind_payload(binding.name, binding.ty.clone(), case_span)?;
                if let Pattern::Variant { bindings, .. } = &case.patterns[0][0] {
                    self.hover_local(bindings[binding.position].1, local);
                }
                vec![Some(local)]
            } else {
                Vec::new()
            };

            self.match_arm_body(
                case,
                needs_value,
                expected,
                case_span,
                &mut result,
                &mut block,
            )?;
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

    fn match_arm_body(
        &mut self,
        case: &Case,
        needs_value: bool,
        expected: Option<&Type>,
        case_span: Span,
        result: &mut MatchResult,
        block: &mut ir::Block,
    ) -> Result<(), Diagnostic> {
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
        Ok(())
    }

    fn match_pattern<'case>(
        &self,
        pattern: &'case Pattern,
        source: &Type,
        span: Span,
    ) -> Result<CheckedPattern<'case>, Diagnostic> {
        match pattern {
            Pattern::Wildcard => Ok((CaseKey::Wildcard, None, Vec::new())),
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
                Ok((key, Some(test), Vec::new()))
            }
            Pattern::Variant { path, bindings } => {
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
                let packed = fields.as_ref().and_then(payload_fields);
                let arity = packed.map_or(usize::from(fields.is_some()), <[_]>::len);
                if bindings.len() != arity {
                    return Err(Diagnostic::new(
                        span,
                        format!("{} needs {arity} payload patterns", path.join("::")),
                    ));
                }
                let bindings = bindings
                    .iter()
                    .enumerate()
                    .filter(|(_, (name, _))| name != "_")
                    .map(|(position, (name, _))| PayloadBinding {
                        name,
                        ty: packed.map_or_else(
                            || fields.clone().unwrap(),
                            |fields| source_type(&fields[position].1),
                        ),
                        position,
                        packed: packed.and(fields.as_ref()).cloned(),
                    })
                    .collect();
                Ok((CaseKey::Variant(index), None, bindings))
            }
        }
    }
}
