use super::*;

/// A shared traversal for source transformations. Hooks can replace nodes on entry or exit.
pub(crate) trait Visit {
    fn expr(&mut self, expr: &mut Expr) -> Result<(), Diagnostic> {
        walk_expr(self, expr)
    }
    fn block(&mut self, block: &mut Block) -> Result<(), Diagnostic> {
        walk_block(self, block)
    }
    fn ty(&mut self, ty: &mut Type) -> Result<(), Diagnostic> {
        walk_type(self, ty)
    }
    fn pattern(&mut self, _pattern: &mut Pattern) -> Result<(), Diagnostic> {
        Ok(())
    }
    fn type_pattern(&mut self, pattern: &mut Type) -> Result<(), Diagnostic> {
        self.ty(pattern)
    }
    fn source_span(&mut self, _span: &mut vita_parser::ast::Span) {}
    fn binding(&mut self, _name: &mut String) {}
    fn param(&mut self, param: &mut Param) -> Result<(), Diagnostic> {
        self.binding(&mut param.name);
        if let Some(span) = &mut param.name_span {
            self.source_span(span);
        }
        if let Some(ty) = &mut param.ty {
            self.ty(ty)?;
        }
        Ok(())
    }
    fn mapping_arm(&mut self, arm: &mut vita_parser::ast::MappingArm) -> Result<(), Diagnostic> {
        if let Some((name, span)) = &mut arm.binding {
            self.binding(name);
            self.source_span(span);
        }
        self.expr(&mut arm.body)
    }
    fn function(&mut self, func: &mut Function) -> Result<(), Diagnostic> {
        walk_function(self, func)
    }
}
pub(crate) fn walk_function(
    v: &mut (impl Visit + ?Sized),
    func: &mut Function,
) -> Result<(), Diagnostic> {
    if let Some(source) = &mut func.source {
        v.source_span(&mut source.name);
        v.source_span(&mut source.header);
    }
    for p in &mut func.params {
        v.param(p)?;
    }
    if let Some(t) = &mut func.return_type {
        v.ty(t)?;
    }
    for param in &mut func.params {
        if let Some(arms) = param
            .variadic
            .as_mut()
            .and_then(|pack| pack.mapping.as_mut())
        {
            for arm in arms {
                for ty in arm.patterns.iter_mut().flatten() {
                    v.type_pattern(ty)?;
                }
                v.mapping_arm(arm)?;
            }
        }
    }
    v.block(&mut func.body)
}
pub(crate) fn walk_type(v: &mut (impl Visit + ?Sized), ty: &mut Type) -> Result<(), Diagnostic> {
    match ty {
        Type::Array { element, len } => {
            if let Some(ArrayLength::Binding(value)) = len {
                v.expr(value)?;
            }
            v.ty(element)?;
        }
        Type::Named { args, .. } => {
            for a in args {
                v.ty(a)?;
            }
        }
        Type::Unit => {}
    }
    Ok(())
}
pub(crate) fn walk_stmt(v: &mut (impl Visit + ?Sized), s: &mut Stmt) -> Result<(), Diagnostic> {
    match s {
        Stmt::Bind {
            name,
            name_span,
            ty,
            value,
        } => {
            v.source_span(name_span);
            v.expr(value)?;
            if let Some(t) = ty {
                v.ty(t)?;
            }
            v.binding(name);
        }
        Stmt::Assign { target, value, .. } => {
            v.expr(target)?;
            v.expr(value)?;
        }
        Stmt::Expr(e) | Stmt::Return(Some(e)) => v.expr(e)?,
        Stmt::If { branches, fallback } => {
            for (c, b) in branches {
                v.expr(c)?;
                v.block(b)?;
            }
            if let Some(b) = fallback {
                v.block(b)?;
            }
        }
        Stmt::Loop { header, body } => {
            match header {
                LoopHeader::While(c) => v.expr(c)?,
                LoopHeader::Each {
                    name,
                    name_span,
                    iterable,
                    range_end,
                } => {
                    v.source_span(name_span);
                    v.expr(iterable)?;
                    if let Some((end, _)) = range_end {
                        v.expr(end)?;
                    }
                    v.binding(name);
                }
                _ => {}
            }
            v.block(body)?;
        }
        _ => {}
    }
    Ok(())
}
pub(crate) fn walk_block(v: &mut (impl Visit + ?Sized), b: &mut Block) -> Result<(), Diagnostic> {
    for s in &mut b.statements {
        walk_stmt(v, s)?;
    }
    if let Some(t) = &mut b.tail {
        v.expr(t)?;
    }
    Ok(())
}
pub(crate) fn walk_expr(v: &mut (impl Visit + ?Sized), e: &mut Expr) -> Result<(), Diagnostic> {
    match &mut e.kind {
        ExprKind::Name(_) | ExprKind::Literal(_) => {}
        ExprKind::Array(vals) => {
            for x in vals {
                v.expr(x)?;
            }
        }
        ExprKind::ArrayRepeat { value, count } => {
            v.expr(value)?;
            v.expr(count)?;
        }
        ExprKind::Block(b) => v.block(b)?,
        ExprKind::Share(x) | ExprKind::Unary { value: x, .. } => v.expr(x)?,
        ExprKind::Binary { left, right, .. } => {
            v.expr(left)?;
            v.expr(right)?;
        }
        ExprKind::Call { callee, args } => {
            v.expr(callee)?;
            for x in args {
                v.expr(x)?;
            }
        }
        ExprKind::Field { receiver, .. } => {
            if let Some(x) = receiver {
                v.expr(x)?;
            }
        }
        ExprKind::Index { base, index } => {
            v.expr(base)?;
            v.expr(index)?;
        }
        ExprKind::Slice {
            base, start, end, ..
        } => {
            v.expr(base)?;
            v.expr(start)?;
            v.expr(end)?;
        }
        ExprKind::If { condition, yes, no } => {
            v.expr(condition)?;
            v.block(yes)?;
            v.block(no)?;
        }
        ExprKind::Match { subjects, cases } => {
            for subject in subjects {
                v.expr(subject)?;
            }
            for c in cases {
                for pattern in c.patterns.iter_mut().flatten() {
                    v.pattern(pattern)?;
                }
                v.expr(&mut c.body)?;
            }
        }
        ExprKind::Record { ty, fields } => {
            if let Some(t) = ty {
                v.ty(t)?;
            }
            for (_, x) in fields {
                v.expr(x)?;
            }
        }
        ExprKind::Lambda { params, body } => {
            for p in params {
                v.param(p)?;
            }
            v.expr(body)?;
        }
    }
    Ok(())
}
