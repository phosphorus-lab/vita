// Runtime dimensions belong to a binding or call frame. The array layout and
// calling convention remain the same as for an implicit-length dimension.
use super::*;

pub(super) fn fixed_length(
    len: &Option<ast::ArrayLength>,
    span: Span,
) -> Result<Option<usize>, Diagnostic> {
    match len {
        Some(ast::ArrayLength::Fixed(n)) => Ok(Some(*n)),
        None => Ok(None),
        Some(ast::ArrayLength::Binding(_)) => Err(Diagnostic::new(
            span,
            "a variable array length requires a binding, parameter or return annotation",
        )),
    }
}

/// Separate the ABI layout from the value constraints on its leading array axes.
pub(super) fn binding_layout(ty: &ast::Type) -> std::borrow::Cow<'_, ast::Type> {
    let mut current = ty;
    while let ast::Type::Array { element, len } = current {
        if matches!(len, Some(ast::ArrayLength::Binding(_))) {
            let mut layout = ty.clone();
            let mut axis = &mut layout;
            while let ast::Type::Array { element, len } = axis {
                if matches!(len, Some(ast::ArrayLength::Binding(_))) {
                    *len = None;
                }
                axis = element;
            }
            return std::borrow::Cow::Owned(layout);
        }
        current = element;
    }
    std::borrow::Cow::Borrowed(ty)
}

fn named_axes(ty: Option<&ast::Type>) -> impl Iterator<Item = (usize, &Expr, &str)> {
    let mut current = ty;
    let mut axis = 0;
    std::iter::from_fn(move || {
        while let Some(ast::Type::Array { element, len }) = current {
            let index = axis;
            axis += 1;
            current = Some(element);
            if let Some(ast::ArrayLength::Binding(bound)) = len
                && let ExprKind::Name(path) = &bound.kind
                && let [name] = path.as_slice()
            {
                return Some((index, &**bound, name.as_str()));
            }
        }
        None
    })
}

pub(super) fn mapped_witnesses(function: &ast::Function) -> Vec<usize> {
    let names: std::collections::HashSet<_> = function
        .params
        .iter()
        .filter_map(|param| param.ty.as_ref())
        .chain(function.return_type.as_ref())
        .flat_map(|ty| named_axes(Some(ty)).map(|(_, _, name)| name))
        .collect();
    function
        .params
        .iter()
        .take_while(|param| param.variadic.is_none())
        .enumerate()
        .filter_map(|(index, param)| names.contains(param.name.as_str()).then_some(index))
        .collect()
}

pub(super) type Witnesses = HashMap<String, usize>;

impl Compiler<'_> {
    pub(super) fn binding_annotation(
        &self,
        ty: &ast::Type,
        generics: &HashMap<String, Type>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        self.annotation(&binding_layout(ty), generics, span)
    }
}

impl Checker<'_, '_> {
    /// Save scalar values before evaluating the initializer or entering the body.
    pub(super) fn capture_dimensions(
        &mut self,
        ty: Option<&ast::Type>,
        setup: &mut Vec<Statement>,
    ) -> Result<Vec<(usize, usize)>, Diagnostic> {
        self.capture_signature_dimensions(ty, &Witnesses::new(), setup)
    }

    pub(super) fn capture_signature_dimensions(
        &mut self,
        ty: Option<&ast::Type>,
        witnesses: &Witnesses,
        setup: &mut Vec<Statement>,
    ) -> Result<Vec<(usize, usize)>, Diagnostic> {
        let mut dimensions = Vec::new();
        for (axis, bound, name) in named_axes(ty) {
            let local = if let Some(&local) = witnesses.get(name) {
                local
            } else {
                let value = self.scalar(bound, Some(Scalar::Usize))?;
                let local = self.temporary(Type::Scalar(Scalar::Usize), false, "<array length>");
                setup.push(Statement::Initialize { local, value });
                local
            };
            dimensions.push((axis, local));
        }
        Ok(dimensions)
    }

    pub(super) fn dimension_parameters(
        &mut self,
        function: &ast::Function,
        parameters: &[usize],
        span: Span,
    ) -> Result<(Witnesses, Vec<usize>), Diagnostic> {
        let mut witnesses = Witnesses::new();
        let mut hidden = Vec::new();
        for index in mapped_witnesses(function) {
            require_type(
                Some(&Type::Cell(Scalar::Usize)),
                &self.locals[parameters[index]].ty,
                span,
            )?;
            let local = self.temporary(Type::Scalar(Scalar::Usize), false, "<input array length>");
            witnesses.insert(function.params[index].name.clone(), local);
            hidden.push(local);
        }
        Ok((witnesses, hidden))
    }

    pub(super) fn check_mapper_dimensions(
        &mut self,
        function: &ast::Function,
        prefix: &[usize],
        witnesses: &Witnesses,
        has_return: bool,
        setup: &mut Vec<Statement>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for (param, &local) in function.params.iter().zip(prefix) {
            let mut bounds = Vec::new();
            for (axis, _, name) in named_axes(param.ty.as_ref()) {
                let bound = if let Some(&bound) = witnesses.get(name) {
                    let checked =
                        self.check_dimensions(self.local(local, span), &[(axis, bound)], span);
                    setup.push(Statement::Evaluate(checked));
                    bound
                } else {
                    // The suffix has yet to run. Preserve the incoming extent
                    // until the target can check it against that suffix value.
                    let value = expression(
                        Type::Scalar(Scalar::Usize),
                        IrExpr::Primitive {
                            op: ir::PrimitiveOp::ArrayExtent(axis),
                            args: vec![self.local(local, span)],
                        },
                        span,
                    );
                    let bound =
                        self.temporary(Type::Scalar(Scalar::Usize), false, "<array length>");
                    setup.push(Statement::Initialize {
                        local: bound,
                        value,
                    });
                    bound
                };
                bounds.push((axis, bound));
            }
            if !bounds.is_empty() {
                self.binding_dimensions.insert(local, bounds);
            }
        }
        if has_return {
            self.result_dimensions = named_axes(function.return_type.as_ref())
                .map(|(axis, bound, name)| {
                    witnesses.get(name).copied().map(|local| (axis, local)).ok_or_else(|| {
                        Diagnostic::new(self.span(bound), "a mapper return cannot use an array length from a trailing parameter")
                    })
                })
                .collect::<Result<_, _>>()?;
        }
        Ok(())
    }

    // A match expression initializes its synthetic result slot in the selected
    // arm. Give freshly built arrays in those arms the same context as if arms.
    fn contextualize_match(
        &self,
        block: &mut ir::Block,
        result: usize,
        bounds: &[(usize, usize)],
        depth: usize,
    ) {
        for statement in &mut block.statements {
            match statement {
                Statement::Initialize { local, value } if *local == result => {
                    self.contextualize_empty(value, bounds, depth)
                }
                Statement::Block(body) => self.contextualize_match(body, result, bounds, depth),
                Statement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    self.contextualize_match(then_block, result, bounds, depth);
                    self.contextualize_match(else_block, result, bounds, depth);
                }
                Statement::Match { arms, .. } => {
                    for arm in arms {
                        self.contextualize_match(&mut arm.body, result, bounds, depth);
                    }
                }
                _ => {}
            }
        }
    }

    // An empty array has no first row to carry its inner extents. Supply
    // missing extents on new literals only; existing array values keep theirs.
    pub(super) fn contextualize_empty(
        &self,
        value: &mut Expression,
        bounds: &[(usize, usize)],
        depth: usize,
    ) {
        if !bounds.iter().any(|&(axis, _)| axis > depth) {
            return;
        }
        let may_be_empty = match &mut value.kind {
            IrExpr::BlockValue { block, value } => {
                if let IrExpr::Local(local) = value.kind
                    && block.locals.contains(&local)
                    && self.locals[local].name == "<match result>"
                {
                    self.contextualize_match(block, local, bounds, depth);
                } else {
                    self.contextualize_empty(value, bounds, depth);
                }
                return;
            }
            IrExpr::CellAccess { cell, .. } => {
                self.contextualize_empty(cell, bounds, depth);
                return;
            }
            IrExpr::IfValue {
                then_value,
                else_value,
                ..
            } => {
                self.contextualize_empty(then_value, bounds, depth);
                self.contextualize_empty(else_value, bounds, depth);
                return;
            }
            IrExpr::CellArrayNew(children) => {
                for child in &mut *children {
                    self.contextualize_empty(child, bounds, depth + 1);
                }
                children.is_empty()
            }
            IrExpr::Primitive {
                op: ir::PrimitiveOp::ArrayRepeat,
                args,
            } => {
                self.contextualize_empty(&mut args[1], bounds, depth + 1);
                !matches!(args[0].kind, IrExpr::Integer(n) if n > 0)
            }
            _ => return,
        };
        if may_be_empty {
            for &(axis, local) in bounds {
                if axis <= depth || value.ty.array_dimensions().nth(axis - depth) != Some(None) {
                    continue;
                }
                let span = value.span;
                let array = std::mem::replace(value, unit(span));
                *value = expression(
                    array.ty.clone(),
                    IrExpr::Primitive {
                        op: ir::PrimitiveOp::InitializeEmptyExtent(axis - depth - 1),
                        args: vec![array, self.local(local, span)],
                    },
                    span,
                );
            }
        }
    }

    pub(super) fn check_dimensions(
        &self,
        mut value: Expression,
        dimensions: &[(usize, usize)],
        span: Span,
    ) -> Expression {
        self.contextualize_empty(&mut value, dimensions, 0);
        for &(axis, local) in dimensions {
            value = expression(
                value.ty.clone(),
                IrExpr::CheckArrayLength {
                    array: Box::new(value),
                    axis,
                    length: Box::new(self.local(local, span)),
                },
                span,
            );
        }
        value
    }

    pub(super) fn bind_value(
        &mut self,
        name: &str,
        name_span: ast::Span,
        ty: Option<&ast::Type>,
        init: &Expr,
    ) -> Result<(Statement, bool), Diagnostic> {
        let span = self.span(init);
        let expected = ty
            .map(|ty| self.compiler.binding_annotation(ty, &self.generics, span))
            .transpose()?;
        let mut setup = Vec::new();
        let bounds = self.capture_dimensions(ty, &mut setup)?;
        let value = self.expr(init, expected.as_ref())?;
        if expression_terminates(&value) {
            setup.push(Statement::Evaluate(value));
            return Ok((
                Statement::Block(ir::Block {
                    statements: setup,
                    locals: Vec::new(),
                    returns: true,
                }),
                true,
            ));
        }
        if value.ty == Type::Unit {
            return Err(Diagnostic::new(
                span,
                "binding a unit value is not implemented",
            ));
        }
        let binding_type = match expected {
            Some(array @ Type::CellArray(..)) => array,
            _ => return_abi(source_type(&value.ty), false),
        };
        // A repeat reads its count before any element runs. When it reads
        // the same binding as the outer extent, equality is already proven.
        let same_count = matches!((ty, &init.kind),
            (Some(ast::Type::Array { len: Some(ast::ArrayLength::Binding(bound)), .. }), ExprKind::ArrayRepeat { count, .. })
            if matches!((&bound.kind, &count.kind), (ExprKind::Name(a), ExprKind::Name(b)) if a == b));
        let checked = if same_count { &bounds[1..] } else { &bounds };
        let value = self.check_dimensions(cell(value, false), checked, span);
        let local = self.declare(name, binding_type, span)?;
        self.hover_local(name_span, local);
        let bind = Statement::Initialize { local, value };
        if bounds.is_empty() {
            return Ok((bind, false));
        }
        self.binding_dimensions.insert(local, bounds);
        setup.push(bind);
        Ok((
            Statement::Block(ir::Block {
                statements: setup,
                locals: Vec::new(),
                returns: false,
            }),
            false,
        ))
    }
}

impl Checker<'_, '_> {
    /// The pack adds an outer dimension. Bounds on the declared element type
    /// therefore constrain axes starting at one on the assembled array.
    pub(super) fn bind_variadic_shape(
        &mut self,
        param: &ast::Param,
        ty: Type,
        values: Vec<Expression>,
        witnesses: &Witnesses,
        setup: &mut ir::Block,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let mut bounds =
            self.capture_signature_dimensions(param.ty.as_ref(), witnesses, &mut setup.statements)?;
        for (axis, _) in &mut bounds {
            *axis += 1;
        }
        let value = self.check_dimensions(
            expression(ty.clone(), IrExpr::CellArrayNew(values), span),
            &bounds,
            span,
        );
        let local = self.declare(&param.name, ty, span)?;
        if let Some(at) = param.name_span {
            self.hover_local(at, local);
        }
        if !bounds.is_empty() {
            self.binding_dimensions.insert(local, bounds);
        }
        setup.locals.push(local);
        setup
            .statements
            .push(Statement::Initialize { local, value });
        Ok(())
    }
}
