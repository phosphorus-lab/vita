use super::*;

#[derive(Clone)]
pub(super) struct Mapper {
    pub ordinal: usize,
    pub function: usize,
    pub outcome: Type,
    pub terminates: bool,
    pub may_return: bool,
    pub forward_fixed: bool,
}

pub(super) struct MapperDraft {
    ordinal: usize,
    input: Type,
    element: Type,
    arm: ast::MappingArm,
    terminates: bool,
}

pub(super) fn parameters(
    parameters: &[ast::Param],
    argument_count: usize,
) -> Option<impl Iterator<Item = &ast::Param>> {
    let pack = parameters.iter().position(|param| param.variadic.is_some());
    let fixed = parameters.len() - usize::from(pack.is_some());
    if argument_count < fixed || pack.is_none() && argument_count != fixed {
        return None;
    }
    let extra = argument_count - fixed;
    Some(parameters.iter().flat_map(move |param| {
        std::iter::repeat_n(param, if param.variadic.is_some() { extra } else { 1 })
    }))
}

pub(super) fn mapping_outcome(
    ty: Type,
    returned: bool,
    value: Expression,
    span: Span,
) -> Expression {
    let tag = integer(i128::from(returned), Scalar::Usize, span);
    let mut fields = vec![cell(tag, false)];
    if value.ty == Type::Unit {
        // Preserve effects in a unit return before constructing the tag.
        let mut block = empty_block();
        block.statements.push(Statement::Evaluate(value));
        return block_value(
            block,
            expression(ty, IrExpr::CellRecordNew(fields), span),
            span,
        );
    }
    fields.push(cell(value, false));
    expression(ty, IrExpr::CellRecordNew(fields), span)
}

fn mapping_prefix_names<'a>(params: &'a [ast::Param], pack: &'a ast::Variadic) -> Vec<&'a str> {
    let inherited_start = params.len() - pack.inherited_prefix.len();
    params
        .iter()
        .enumerate()
        .map(|(index, param)| {
            if index < inherited_start {
                param.name.as_str()
            } else {
                pack.inherited_prefix[index - inherited_start].as_str()
            }
        })
        .collect()
}

fn first_forwarded_parameter(function: &ast::Function) -> usize {
    usize::from(
        !function.name.starts_with(records::SCALAR_METHOD)
            && function
                .params
                .first()
                .is_some_and(|param| param.name == records::RECEIVER),
    )
}

fn mapped_payload_type(fixed: &[Type], element: Type) -> Type {
    if fixed.is_empty() {
        return element;
    }
    let mut fields = vec![("element".into(), element)];
    for (index, ty) in fixed.iter().enumerate() {
        fields.push((format!("binding{index}"), return_abi(ty.clone(), false)));
        fields.push((format!("grant{index}"), Type::Cell(Scalar::Bool)));
    }
    Type::CellRecord {
        name: "#mapped-prefix".into(),
        fields,
    }
}

// Only writes to a binding slot can change the cell or its grant. A shared
// write through a slot can already be observed through the old cell.
fn fixed_place(value: &Expr, fixed: &[&str]) -> bool {
    match &value.kind {
        ExprKind::Name(path) => matches!(path.as_slice(), [name] if fixed.contains(&name.as_str())),
        ExprKind::Index { base, .. } | ExprKind::Share(base) => fixed_place(base, fixed),
        ExprKind::Field { receiver, .. } => receiver
            .as_deref()
            .is_some_and(|base| fixed_place(base, fixed)),
        _ => false,
    }
}

fn may_rebind_fixed(value: &Expr, fixed: &[&str]) -> bool {
    let nested = |value: &Expr| may_rebind_fixed(value, fixed);
    returns::find_operand(value, |value| nested(value).then_some(())).is_some()
        || match &value.kind {
            ExprKind::Call { callee, .. } => match &callee.kind {
                ExprKind::Name(_) | ExprKind::Field { .. } | ExprKind::Index { .. } => {
                    fixed_place(callee, fixed)
                }
                _ => true,
            },
            ExprKind::Block(block) => block_may_rebind_fixed(block, fixed),
            ExprKind::If { yes, no, .. } => {
                block_may_rebind_fixed(yes, fixed) || block_may_rebind_fixed(no, fixed)
            }
            ExprKind::Match { cases, .. } => cases.iter().any(|case| nested(&case.body)),
            _ => false,
        }
}

fn block_may_rebind_fixed(block: &ast::Block, fixed: &[&str]) -> bool {
    let nested = |value: &Expr| may_rebind_fixed(value, fixed);
    let branch = |block: &ast::Block| block_may_rebind_fixed(block, fixed);
    block.statements.iter().any(|statement| match statement {
        Stmt::Assign { target, value, .. } => {
            (!matches!(target.kind, ExprKind::Share(_)) && fixed_place(target, fixed))
                || nested(target)
                || nested(value)
        }
        Stmt::Bind { value, .. } | Stmt::Expr(value) => nested(value),
        Stmt::If { branches, fallback } => {
            branches
                .iter()
                .any(|(condition, body)| nested(condition) || branch(body))
                || fallback.as_ref().is_some_and(branch)
        }
        Stmt::Loop { header, body } => {
            returns::loop_input(header).is_some_and(nested) || branch(body)
        }
        Stmt::Return(value) => value.as_ref().is_some_and(nested),
        Stmt::Break | Stmt::Continue => false,
    }) || block.tail.as_deref().is_some_and(nested)
}

pub(super) struct ParameterSetup {
    pub locals: Vec<usize>,
    pub prelude: ir::Block,
    pub drafts: Vec<MapperDraft>,
}

impl Checker<'_, '_> {
    #[inline(never)]
    pub(super) fn prepare_parameters(
        &mut self,
        function: &ast::Function,
        parameters: Vec<Type>,
        span: Span,
    ) -> Result<ParameterSetup, Diagnostic> {
        let mut parameter_locals = Vec::new();
        let expanded = variadics::parameters(&function.params, parameters.len())
            .expect("call arity checked before specialization");
        let mut pack_inputs = Vec::new();
        let mut mapper_drafts = Vec::new();
        let mut fixed = Vec::new();
        for (parameter, ty) in expanded.zip(parameters) {
            let ty = match ty {
                Type::Scalar(scalar) => Type::Cell(scalar),
                ty @ (Type::CellArray(..) | Type::CellEnum { .. } | Type::CellRecord { .. }) => ty,
                _ => {
                    return Err(Diagnostic::new(
                        span,
                        "function parameters support scalar, array, enum, and record types",
                    ));
                }
            };
            let local = if parameter.variadic.is_some() {
                let local = self.temporary(ty, true, "#pack");
                pack_inputs.push((parameter_locals.len(), local));
                local
            } else {
                let local = self.declare(&parameter.name, ty, span)?;
                if let Some(name_span) = parameter.name_span {
                    self.hover_local(name_span, local);
                }
                fixed.push((parameter, local));
                local
            };
            parameter_locals.push(local);
        }
        let (witnesses, hidden) = if !pack_inputs.is_empty()
            && function.params.iter().any(|param| {
                param
                    .variadic
                    .as_ref()
                    .is_some_and(|pack| pack.mapping.is_some())
            }) {
            self.dimension_parameters(function, &parameter_locals, span)?
        } else {
            (dimensions::Witnesses::new(), Vec::new())
        };
        let mut setup = Vec::new();
        for (param, local) in fixed {
            let bounds =
                self.capture_signature_dimensions(param.ty.as_ref(), &witnesses, &mut setup)?;
            if !bounds.is_empty() {
                let at = param
                    .name_span
                    .map_or(span, |s| self.compiler.locations.span(s.start));
                let value = self.check_dimensions(self.local(local, at), &bounds, at);
                setup.push(Statement::Evaluate(value));
                self.binding_dimensions.insert(local, bounds);
            }
        }
        self.result_dimensions = self.capture_signature_dimensions(
            function.return_type.as_ref(),
            &witnesses,
            &mut setup,
        )?;
        let mut prelude = ir::Block {
            statements: setup,
            locals: Vec::new(),
            returns: false,
        };
        if let Some(param) = function
            .params
            .iter()
            .find(|param| param.variadic.is_some())
        {
            let at = param
                .name_span
                .map_or(span, |s| self.compiler.locations.span(s.start));
            mapper_drafts = self.variadic_parameter(
                param,
                &pack_inputs,
                &mut parameter_locals,
                &witnesses,
                &mut prelude,
                at,
            )?;
        }
        parameter_locals.extend(hidden);
        Ok(ParameterSetup {
            locals: parameter_locals,
            prelude,
            drafts: mapper_drafts,
        })
    }

    #[inline(never)]
    pub(super) fn prepare_recursive_mappers(
        &mut self,
        index: usize,
        drafts: Vec<MapperDraft>,
    ) -> Result<(), Diagnostic> {
        if drafts.is_empty() {
            return Ok(());
        }
        // Recursive call sites need the mapper ABI while the callee is being checked.
        let provisional = self
            .result
            .clone()
            .or_else(|| self.compiler.infer_result(index, false))
            .or_else(|| self.compiler.infer_result(index, true));
        self.compiler.instances[index].pending_mappers = drafts;
        if let Some(ty) = provisional {
            let result = return_abi(ty, self.entry);
            self.compiler.instances[index].result = Some(result);
            self.compiler.activate_mappers(index)?;
        }
        Ok(())
    }

    pub(super) fn variadic_parameter(
        &mut self,
        param: &ast::Param,
        inputs: &[(usize, usize)],
        parameters: &mut [usize],
        witnesses: &dimensions::Witnesses,
        setup: &mut ir::Block,
        span: Span,
    ) -> Result<Vec<MapperDraft>, Diagnostic> {
        let pack = param.variadic.as_ref().unwrap();
        let element =
            self.compiler
                .binding_annotation(param.ty.as_ref().unwrap(), &self.generics, span)?;
        let mut drafts = Vec::new();
        let mut values = Vec::new();
        let function = &self.compiler.functions[self.declaration];
        let prefix: Vec<_> = function
            .params
            .iter()
            .take_while(|param| param.variadic.is_none())
            .cloned()
            .collect();
        let prefix_names = mapping_prefix_names(&prefix, pack);
        for &(ordinal, input) in inputs {
            let local = if let Some(arms) = &pack.mapping {
                let actual = self.locals[input].ty.clone();
                let arm = self.select_mapping(arms, &actual, span)?;
                // Check the selected arm in the callee so its returns participate in
                // ordinary inference. The caller executes its separately lowered copy.
                let scope = std::mem::take(&mut self.scopes[0]);
                self.scopes[0].extend(
                    prefix_names
                        .iter()
                        .zip(parameters.iter())
                        .map(|(&name, &local)| (name.to_owned(), local)),
                );
                self.mapper_preview = true;
                self.scopes.push(HashMap::new());
                self.mapping_binding(arm, input);
                let value = self.expr(&arm.body, Some(&element))?;
                self.scopes.pop();
                self.mapper_preview = false;
                self.scopes[0] = scope;
                let terminates = expression_terminates(&value);
                drafts.push(MapperDraft {
                    ordinal,
                    input: actual,
                    element: element.clone(),
                    arm: arm.clone(),
                    terminates,
                });
                if terminates {
                    // The staged caller cannot reach the body for this specialization.
                    // The preview expression may contain type-only recursive calls.
                    setup.statements = vec![Statement::Loop {
                        body: empty_block(),
                        breaks: false,
                        span,
                    }];
                    setup.returns = true;
                    return Ok(drafts);
                }
                let local = self.temporary(return_abi(element.clone(), false), true, "#mapped");
                parameters[ordinal] = local;
                local
            } else {
                input
            };
            values.push(cell(self.local(local, span), false));
        }
        let ty = array_type(element, Some(inputs.len()), span)?;
        self.bind_variadic_shape(param, ty, values, witnesses, setup, span)?;
        Ok(drafts)
    }

    pub(super) fn preview_partial_mapping(
        &self,
        call: &super::variadic_call::PartialCall<'_>,
        span: Span,
    ) -> Result<Option<Type>, Diagnostic> {
        let function = &self.compiler.functions[call.declaration];
        let Some((ordinal, arms)) =
            function
                .params
                .iter()
                .enumerate()
                .find_map(|(ordinal, param)| {
                    Some((ordinal, param.variadic.as_ref()?.mapping.as_ref()?))
                })
        else {
            return Ok(None);
        };
        let count = call.total - (function.params.len() - 1);
        for actual in call.parameters.iter().skip(ordinal).take(count) {
            let arm = self
                .compiler
                .select_mapping_arm(arms, actual, call.generics, span)?;
            if returns::contains_return(&arm.body) {
                let annotation = function
                    .return_type
                    .as_ref()
                    .map(|ty| self.compiler.binding_annotation(ty, call.generics, span))
                    .transpose()?;
                let result = annotation
                    .or_else(|| call.expected.cloned())
                    .unwrap_or(Type::Unit);
                return Ok(Some(return_abi(result, false)));
            }
        }
        Ok(None)
    }

    pub(super) fn partial_mappers(
        &mut self,
        declaration: usize,
        parameters: &[Type],
        generics: &HashMap<String, Type>,
        total_args: usize,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Option<(Vec<Mapper>, Type)>, Diagnostic> {
        if self.compiler.return_probe.is_some() {
            return Ok(None);
        }
        let function = &self.compiler.functions[declaration];
        let Some((pack_ordinal, (param, arms))) =
            function
                .params
                .iter()
                .enumerate()
                .find_map(|(ordinal, param)| {
                    Some((ordinal, (param, param.variadic.as_ref()?.mapping.as_ref()?)))
                })
        else {
            return Ok(None);
        };
        if parameters.len() <= pack_ordinal || total_args < function.params.len() {
            return Ok(None);
        }
        let count = total_args - (function.params.len() - 1);
        let end = parameters.len().min(pack_ordinal + count);
        if end == pack_ordinal {
            return Ok(None);
        }
        let element =
            self.compiler
                .binding_annotation(param.ty.as_ref().unwrap(), generics, span)?;
        let annotation = function
            .return_type
            .as_ref()
            .map(|ty| self.compiler.binding_annotation(ty, generics, span))
            .transpose()?;
        let result = annotation.or_else(|| expected.cloned());
        let mut draft_checker =
            Checker::new(self.compiler, declaration, result, false, generics.clone());
        let prefix = &function.params[..pack_ordinal];
        let prefix_names = mapping_prefix_names(prefix, param.variadic.as_ref().unwrap());
        for (name, ty) in prefix_names.into_iter().zip(parameters) {
            draft_checker.declare(name, return_abi(ty.clone(), false), span)?;
        }
        draft_checker.mapper_preview = true;
        let mut drafts = Vec::new();
        for (ordinal, actual) in parameters.iter().enumerate().take(end).skip(pack_ordinal) {
            let actual = return_abi(actual.clone(), false);
            let arm = draft_checker.select_mapping(arms, &actual, span)?;
            let input = draft_checker.temporary(actual.clone(), true, "#argument");
            draft_checker.scopes.push(HashMap::new());
            draft_checker.mapping_binding(arm, input);
            let value = draft_checker.expr(&arm.body, Some(&element))?;
            draft_checker.scopes.pop();
            let terminates = expression_terminates(&value);
            drafts.push(MapperDraft {
                ordinal,
                input: actual,
                element: element.clone(),
                arm: arm.clone(),
                terminates,
            });
            if terminates {
                break;
            }
        }
        let result = return_abi(draft_checker.result.unwrap_or(Type::Unit), false);
        let owner = MapperOwner {
            declaration,
            parameters,
            generics,
            result: &result,
        };
        let mappers = self.compiler.reserve_mappers(&owner, &drafts)?;
        self.compiler.compile_mappers(&owner, drafts, &mappers)?;
        Ok(Some((mappers, result)))
    }

    fn mapped_payload(
        &mut self,
        value: Expression,
        payload: &Type,
        fixed: &[usize],
        span: Span,
    ) -> Expression {
        if fixed.is_empty() {
            return value;
        }
        let Type::CellRecord { fields, .. } = payload else {
            unreachable!("mapped prefix envelope")
        };
        // Evaluate the mapping before reading its final fixed bindings.
        let element = self.temporary(fields[0].1.clone(), false, "#mapped element");
        let mut setup = empty_block();
        setup.locals.push(element);
        setup.statements.push(Statement::Initialize {
            local: element,
            value: cell(value, false),
        });
        let mut values = vec![self.local(element, span)];
        for &binding in fixed {
            let value = self.local(binding, span);
            let grant = expression(
                Type::Scalar(Scalar::Bool),
                IrExpr::CellGrant(Box::new(value.clone())),
                span,
            );
            values.extend([value, cell(grant, false)]);
        }
        let payload = expression(payload.clone(), IrExpr::CellRecordNew(values), span);
        block_value(setup, payload, span)
    }

    fn mapping_binding(&mut self, arm: &ast::MappingArm, input: usize) {
        if let Some((binding, binding_span)) = &arm.binding {
            self.scopes
                .last_mut()
                .unwrap()
                .insert(binding.clone(), input);
            self.compiler
                .hover(*binding_span, binding, &self.locals[input].ty);
        }
    }

    pub(super) fn select_mapping<'a>(
        &self,
        arms: &'a [ast::MappingArm],
        actual: &Type,
        span: Span,
    ) -> Result<&'a ast::MappingArm, Diagnostic> {
        self.compiler
            .select_mapping_arm(arms, actual, &self.generics, span)
    }
}

pub(super) struct MapperOwner<'a> {
    pub declaration: usize,
    pub parameters: &'a [Type],
    pub generics: &'a HashMap<String, Type>,
    pub result: &'a Type,
}

impl Compiler<'_> {
    pub(super) fn preview_mapping_call(
        &mut self,
        declaration: usize,
        parameters: &[Type],
        generics: &HashMap<String, Type>,
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let function = &self.functions[declaration];
        self.classes.check_bounds(function, generics, span)?;
        if let Some(&index) = self.active_calls.iter().find(|&&index| {
            let instance = &self.instances[index];
            !instance.synthetic && instance.declaration == declaration
        }) {
            let instance = &self.instances[index];
            check_recursive_call(
                function,
                instance.parameters == parameters && &instance.generics == generics,
                span,
            )?;
        }
        self.infer_signature(declaration, parameters, generics, false)
            .or_else(|| self.infer_signature(declaration, parameters, generics, true))
            .or_else(|| expected.cloned())
            .ok_or_else(|| {
                Diagnostic::new(
                    span,
                    format!(
                        "cannot infer the return type of `{}`; add a return type",
                        function.name
                    ),
                )
            })
    }

    #[inline(never)]
    pub(super) fn activate_mappers(&mut self, index: usize) -> Result<(), Diagnostic> {
        let drafts = std::mem::take(&mut self.instances[index].pending_mappers);
        if drafts.is_empty() {
            return Ok(());
        }
        let instance = &self.instances[index];
        let result = instance
            .result
            .clone()
            .expect("mapper requires the resolved callee result");
        let declaration = instance.declaration;
        let parameters = instance.parameters.clone();
        let generics = instance.generics.clone();
        let owner = MapperOwner {
            declaration,
            parameters: &parameters,
            generics: &generics,
            result: &result,
        };
        let mappers = self.reserve_mappers(&owner, &drafts)?;
        self.instances[index].mappers = mappers.clone();
        self.compile_mappers(&owner, drafts, &mappers)
    }

    pub(super) fn reserve_mappers(
        &mut self,
        owner: &MapperOwner<'_>,
        drafts: &[MapperDraft],
    ) -> Result<Vec<Mapper>, Diagnostic> {
        let result = owner.result;
        let function = &self.functions[owner.declaration];
        let first = function
            .params
            .iter()
            .position(|param| param.variadic.is_some())
            .unwrap();
        let fixed_start = first_forwarded_parameter(function);
        let prefix_names = mapping_prefix_names(
            &function.params[..first],
            function.params[first].variadic.as_ref().unwrap(),
        );
        let fixed_names = &prefix_names[fixed_start..];
        let mut mappers = Vec::new();
        for draft in drafts {
            let span = self.locations.span(draft.arm.body.span.start);
            let forward_fixed =
                !fixed_names.is_empty() && may_rebind_fixed(&draft.arm.body, fixed_names);
            let fixed = if forward_fixed {
                &owner.parameters[fixed_start..first]
            } else {
                &[]
            };
            let variants = vec![
                (
                    "Mapped".into(),
                    Some(mapped_payload_type(
                        fixed,
                        return_abi(draft.element.clone(), false),
                    )),
                ),
                (
                    "Returned".into(),
                    (*result != Type::Unit).then(|| result.clone()),
                ),
            ];
            let previous = self.instances.iter().enumerate().find(|(_, instance)| {
                instance.synthetic && instance.declaration == owner.declaration
                    && instance.parameters == owner.parameters
                    && &instance.generics == owner.generics
                    && instance.mapper_ordinal == Some(draft.ordinal)
                    && matches!(&instance.result, Some(Type::CellEnum { variants: existing, .. }) if *existing == variants)
            });
            if let Some((id, instance)) = previous {
                mappers.push(Mapper {
                    ordinal: draft.ordinal,
                    function: id,
                    outcome: instance.result.clone().unwrap(),
                    terminates: draft.terminates,
                    may_return: returns::contains_return(&draft.arm.body),
                    forward_fixed,
                });
                continue;
            }
            if self.instances.len() >= 256 {
                return Err(Diagnostic::new(span, "function instance limit exceeded"));
            }
            let id = self.instances.len();
            let outcome = Type::CellEnum {
                name: format!("#mapping:{id}"),
                variants,
            };
            let parameters = owner.parameters.to_vec();
            let generics = owner.generics.clone();
            self.instances.push(Instance {
                synthetic: true,
                mapper_ordinal: Some(draft.ordinal),
                mappers: Vec::new(),
                pending_mappers: Vec::new(),
                worker_effect: None,
                call_depth: 1,
                callees: Vec::new(),
                declaration: owner.declaration,
                parameters,
                generics,
                result: Some(outcome.clone()),
                call_context: None,
                body: None,
            });
            mappers.push(Mapper {
                ordinal: draft.ordinal,
                function: id,
                outcome,
                terminates: draft.terminates,
                may_return: returns::contains_return(&draft.arm.body),
                forward_fixed,
            });
        }
        Ok(mappers)
    }

    pub(super) fn compile_mappers(
        &mut self,
        owner: &MapperOwner<'_>,
        drafts: Vec<MapperDraft>,
        mappers: &[Mapper],
    ) -> Result<(), Diagnostic> {
        let function = &self.functions[owner.declaration];
        let result = owner.result;
        for (draft, assigned) in drafts.into_iter().zip(mappers) {
            let span = self.locations.span(draft.arm.body.span.start);
            let id = assigned.function;
            if self.instances[id].body.is_some() || self.active_calls.contains(&id) {
                if let Some(&parent) = self.active_calls.last() {
                    self.instances[parent].callees.push((id, span));
                }
                self.record_call(id, span)?;
                continue;
            }
            let outcome = &assigned.outcome;
            let name = format!("{}#mapper.{}", function.name, draft.ordinal);
            let ordinal = function
                .params
                .iter()
                .position(|param| param.variadic.is_some())
                .unwrap();
            let prefix = &function.params[..ordinal];
            let pack = function.params[ordinal].variadic.as_ref().unwrap();
            let names = mapping_prefix_names(prefix, pack);
            self.active_calls.push(id);
            let mut mapper = Checker::new(
                self,
                owner.declaration,
                Some(source_type(result)),
                false,
                owner.generics.clone(),
            );
            mapper.mapped_return = Some(outcome.clone());
            let mut parameters = Vec::new();
            for (name, ty) in names.into_iter().zip(owner.parameters) {
                let local = mapper.declare(name, return_abi(ty.clone(), false), span)?;
                parameters.push(local);
            }
            let input = mapper.temporary(draft.input, true, "#argument");
            parameters.push(input);
            let (witnesses, hidden) = mapper.dimension_parameters(function, &parameters, span)?;
            let mut setup = Vec::new();
            mapper.check_mapper_dimensions(
                function,
                &parameters[..ordinal],
                &witnesses,
                returns::contains_return(&draft.arm.body),
                &mut setup,
                span,
            )?;
            parameters.extend(hidden);
            mapper.scopes.push(HashMap::new());
            mapper.mapping_binding(&draft.arm, input);
            let value = mapper.expr(&draft.arm.body, Some(&draft.element))?;
            let statement = if expression_terminates(&value) {
                Statement::Evaluate(value)
            } else {
                let Type::CellEnum { variants, .. } = outcome else {
                    unreachable!("checked mapper outcome")
                };
                let payload = variants[0].1.as_ref().unwrap();
                let fixed = &parameters[first_forwarded_parameter(function)..ordinal];
                let value = if assigned.forward_fixed {
                    mapper.mapped_payload(value, payload, fixed, span)
                } else {
                    value
                };
                Statement::Return(mapping_outcome(outcome.clone(), false, value, span))
            };
            setup.push(statement);
            let body = ir::Block {
                statements: setup,
                locals: Vec::new(),
                returns: true,
            };
            let locals = mapper.locals;
            self.active_calls.pop();
            self.instances[id].body = Some(ir::Function {
                name,
                parameters,
                receiver: !function.name.starts_with(records::SCALAR_METHOD)
                    && function
                        .params
                        .first()
                        .is_some_and(|param| param.name == records::RECEIVER),
                result: outcome.clone(),
                locals,
                body,
            });
            if let Some(&parent) = self.active_calls.last() {
                self.instances[parent].callees.push((id, span));
            }
            self.record_call(id, span)?;
        }
        Ok(())
    }
}
