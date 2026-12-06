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
        mut ty: Option<&ast::Type>,
        setup: &mut Vec<Statement>,
    ) -> Result<Vec<(usize, usize)>, Diagnostic> {
        let mut dimensions = Vec::new();
        let mut axis = 0;
        while let Some(ast::Type::Array { element, len }) = ty {
            if let Some(ast::ArrayLength::Binding(bound)) = len {
                let value = self.scalar(bound, Some(Scalar::Usize))?;
                let local = self.temporary(Type::Scalar(Scalar::Usize), false, "<array length>");
                setup.push(Statement::Initialize { local, value });
                dimensions.push((axis, local));
            }
            axis += 1;
            ty = Some(element);
        }
        Ok(dimensions)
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
        setup: &mut ir::Block,
        span: Span,
    ) -> Result<(), Diagnostic> {
        let mut bounds = self.capture_dimensions(param.ty.as_ref(), &mut setup.statements)?;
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
