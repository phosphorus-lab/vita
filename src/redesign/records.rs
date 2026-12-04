use super::{enums::EnumDefinitions, origin};
use crate::diagnostic::{Diagnostic, Span};
use crate::ir::Type;
use crate::redesign_prepare::visit::{self, Visit};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use vita_parser::ast::{self, Expr, ExprKind, Function, Item, Literal, Param, Stmt};

pub(super) const RECEIVER: &str = "#receiver";

pub(super) fn static_key(record: &str, method: &str) -> String {
    format!("#associated:{record}:{method}")
}

pub(super) fn method_key(record: &str, method: &str) -> String {
    format!("#method:{}:{method}", base_name(record))
}

#[derive(Default)]
pub(super) struct Records {
    declarations: HashMap<String, Declaration>,
    constructors: HashMap<String, Vec<Function>>,
    layouts: RefCell<HashMap<String, Layout>>,
}

struct Declaration {
    parameters: Vec<String>,
    fields: Vec<Param>,
}

struct Layout {
    arguments: Vec<Type>,
    ty: Type,
}

impl Records {
    pub(super) fn collect(
        items: &mut Vec<Item>,
        enums: &EnumDefinitions,
    ) -> Result<Self, Diagnostic> {
        let mut declarations = HashMap::new();
        let mut declaration_order = Vec::new();
        for item in items.iter() {
            if let Item::Struct {
                name,
                generics,
                fields,
            } = item
            {
                if super::supported_scalar(name).is_some() {
                    return Err(problem(format!("cannot redeclare primitive type `{name}`")));
                }
                if generics.iter().collect::<HashSet<_>>().len() != generics.len() {
                    return Err(problem(format!(
                        "duplicate type parameter on record `{name}`"
                    )));
                }
                let mut field_names = HashSet::new();
                for field in fields {
                    if !field_names.insert(&field.name) {
                        return Err(problem(format!("duplicate field `{name}.{}`", field.name)));
                    }
                    if !generics.is_empty() && field.ty.is_none() {
                        return Err(problem(format!(
                            "generic record field `{name}.{}` requires a type annotation",
                            field.name
                        )));
                    }
                }
                let declaration = Declaration {
                    parameters: generics.clone(),
                    fields: fields.clone(),
                };
                if declarations.insert(name.clone(), declaration).is_some() || enums.contains(name)
                {
                    return Err(problem(format!("duplicate type `{name}`")));
                }
                declaration_order.push(name.clone());
            }
        }

        let mut output = Vec::with_capacity(items.len());
        let mut constructors = HashMap::<String, Vec<Function>>::new();
        for item in std::mem::take(items) {
            let Item::Impl {
                target,
                generics,
                mut methods,
            } = item
            else {
                output.push(item);
                continue;
            };
            let Some((name, arguments)) = nominal(&target) else {
                return Err(problem("an impl target must be a named record type"));
            };
            let Some(declaration) = declarations.get(&name) else {
                return Err(problem(format!("impl for `{name}` is not implemented")));
            };
            if arguments.len() != declaration.parameters.len() {
                return Err(problem(format!(
                    "type parameter count for impl `{name}`: expected {}, got {}",
                    declaration.parameters.len(),
                    arguments.len()
                )));
            }
            if generics.iter().collect::<HashSet<_>>().len() != generics.len() {
                return Err(problem(format!(
                    "duplicate type parameter in impl for `{name}`"
                )));
            }
            if let Some(primitive) = generics
                .iter()
                .find(|param| super::supported_scalar(param).is_some())
            {
                return Err(problem(format!(
                    "primitive type `{primitive}` cannot be an impl type parameter"
                )));
            }
            for mut method in methods.drain(..) {
                if method.generics.iter().any(|name| generics.contains(name)) {
                    return Err(problem(format!(
                        "method `{}::{}` redeclares an impl type parameter",
                        name, method.name
                    )));
                }
                method.generics.splice(0..0, generics.iter().cloned());
                let mut scan = ImplicitReceiver(false);
                scan.block(&mut method.body)?;
                let instance = scan.0 || name.starts_with("#closure");
                if !instance && record_returns(&method).next().is_some() {
                    if method.return_type.is_none() {
                        method.return_type = Some(target.clone());
                    }
                    if generics.is_empty() && method.return_type.as_ref() == Some(&target) {
                        constructors
                            .entry(name.clone())
                            .or_default()
                            .push(method.clone());
                    }
                }
                method.name = if instance {
                    let receiver_type = (!name.starts_with("#closure")).then(|| target.clone());
                    method.params.insert(
                        0,
                        Param {
                            name: RECEIVER.to_string(),
                            name_span: None,
                            ty: receiver_type,
                        },
                    );
                    method_key(&name, &method.name)
                } else {
                    static_key(&name, &method.name)
                };
                output.push(Item::Function(method));
            }
        }
        *items = output;

        let mut records = Self {
            declarations,
            constructors,
            layouts: RefCell::default(),
        };
        // Validate every generic declaration with inert record arguments. This checks
        // that its fields describe a finite layout even when the record is unused.
        for name in &declaration_order {
            let parameters = &records.declarations[name].parameters;
            if !parameters.is_empty() {
                let arguments = parameters
                    .iter()
                    .map(|parameter| Type::CellRecord {
                        name: format!("#parameter:{parameter}"),
                        fields: Vec::new(),
                    })
                    .collect::<Vec<_>>();
                records.instantiate(enums, name, &arguments, &mut Vec::new(), origin())?;
            }
        }
        records.layouts.get_mut().clear();
        for name in &declaration_order {
            if records.declarations[name].parameters.is_empty() {
                records.instantiate(enums, name, &[], &mut Vec::new(), origin())?;
            }
        }
        Ok(records)
    }

    pub(super) fn contains(&self, name: &str) -> bool {
        self.declarations.contains_key(name)
    }

    pub(super) fn infer_arguments(
        &self,
        template: &ast::Type,
        actual: &Type,
        parameters: &[String],
        arguments: &mut HashMap<String, Type>,
    ) {
        if let Some(parameter) = super::declared_generic(template, parameters) {
            arguments
                .entry(parameter.to_string())
                .or_insert_with(|| super::source_type(actual));
        } else if let (ast::Type::Array { element, .. }, Type::CellArray(actual, _)) =
            (template, actual)
        {
            self.infer_arguments(element, actual, parameters, arguments);
        } else if let Some((base, templates)) = nominal(template)
            && let Some(actuals) = self.type_arguments(actual, &base)
        {
            for (template, actual) in templates.iter().zip(&actuals) {
                self.infer_arguments(template, actual, parameters, arguments);
            }
        }
    }

    fn type_arguments(&self, ty: &Type, base: &str) -> Option<Vec<Type>> {
        let Type::CellRecord { name, .. } = ty else {
            return None;
        };
        if base_name(name) != base {
            return None;
        }
        self.layouts
            .borrow()
            .get(name)
            .map(|layout| layout.arguments.clone())
    }

    pub(super) fn instantiate(
        &self,
        enums: &EnumDefinitions,
        base: &str,
        arguments: &[Type],
        active: &mut Vec<String>,
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let declaration = &self.declarations[base];
        if arguments.len() != declaration.parameters.len() {
            return Err(Diagnostic::new(
                span,
                format!(
                    "record `{base}` requires {} type arguments",
                    declaration.parameters.len()
                ),
            ));
        }
        if active.iter().any(|active| active == base) {
            return Err(Diagnostic::new(
                span,
                format!("recursive record field type `{base}` is not implemented"),
            ));
        }
        if active.len() >= 64 {
            return Err(Diagnostic::new(
                span,
                "record type depth exceeds the compiler limit",
            ));
        }
        let name = super::enums::instance_name(base, arguments);
        if let Some(layout) = self.layouts.borrow().get(&name) {
            return Ok(layout.ty.clone());
        }
        let parameters = declaration
            .parameters
            .iter()
            .cloned()
            .zip(arguments.iter().cloned())
            .collect();
        active.push(base.to_string());
        let fields = declaration
            .fields
            .iter()
            .map(|field| {
                let mut ty = if let Some(ty) = &field.ty {
                    enums.resolve(self, ty, &parameters, active, span)?
                } else {
                    self.infer_field(enums, active, base, &field.name)?
                };
                if let Type::Scalar(scalar) = ty {
                    ty = Type::Cell(scalar);
                }
                if !matches!(
                    ty,
                    Type::Cell(_)
                        | Type::CellArray(..)
                        | Type::CellRecord { .. }
                        | Type::CellEnum { .. }
                ) {
                    return Err(Diagnostic::new(
                        span,
                        format!("unsupported field type for `{base}.{}`", field.name),
                    ));
                }
                Ok((field.name.clone(), ty))
            })
            .collect::<Result<Vec<_>, _>>();
        active.pop();
        let ty = Type::CellRecord {
            name: name.clone(),
            fields: fields?,
        };
        self.layouts.borrow_mut().insert(
            name,
            Layout {
                arguments: arguments.to_vec(),
                ty: ty.clone(),
            },
        );
        Ok(ty)
    }

    fn infer_field(
        &self,
        enums: &EnumDefinitions,
        active: &mut Vec<String>,
        record: &str,
        field: &str,
    ) -> Result<Type, Diagnostic> {
        let mut inferred = None;
        for constructor in self.constructors.get(record).into_iter().flatten() {
            for fields in record_returns(constructor) {
                if let Some((_, expr)) = fields.iter().find(|(name, _)| name == field)
                    && let Some(ty) = self.infer_expr(enums, active, expr, &constructor.params)?
                {
                    if inferred.as_ref().is_some_and(|previous| previous != &ty) {
                        return Err(problem(format!(
                            "conflicting initializer types for `{record}.{field}`; add a field type"
                        )));
                    }
                    inferred = Some(ty);
                }
            }
        }
        inferred.ok_or_else(|| {
            problem(format!(
                "cannot infer type of `{record}.{field}`; add a field type"
            ))
        })
    }

    fn infer_expr(
        &self,
        enums: &EnumDefinitions,
        active: &mut Vec<String>,
        expr: &Expr,
        parameters: &[Param],
    ) -> Result<Option<Type>, Diagnostic> {
        match &expr.kind {
            ExprKind::Literal(literal) => {
                let primitive = match literal {
                    Literal::Integer(text) => match text.find(['i', 'u']) {
                        Some(index) => &text[index..],
                        None => "i32",
                    },
                    Literal::Float(text) => text.find('f').map_or("f32", |index| &text[index..]),
                    Literal::Bool(_) => "bool",
                    Literal::Char(_) => "char",
                    Literal::String(_) => "str",
                    Literal::Unit => return Ok(Some(Type::Unit)),
                };
                super::supported_scalar(primitive)
                    .map(Type::Scalar)
                    .map(Some)
                    .ok_or_else(|| problem(format!("type `{primitive}` is not implemented")))
            }
            ExprKind::Unary { value, .. } => self.infer_expr(enums, active, value, parameters),
            ExprKind::Name(path) => {
                let Some([name]) = path.get(..) else {
                    return Ok(None);
                };
                let ty = parameters
                    .iter()
                    .find(|param| param.name == *name)
                    .and_then(|param| param.ty.as_ref());
                ty.map(|ty| enums.resolve(self, ty, &HashMap::new(), active, origin()))
                    .transpose()
            }
            ExprKind::Array(elements) => {
                let Some(first) = elements.first() else {
                    return Ok(None);
                };
                self.infer_expr(enums, active, first, parameters)?
                    .map(|t| super::array_type(t, Some(elements.len()), origin()))
                    .transpose()
            }
            _ => Ok(None),
        }
    }
}

struct ImplicitReceiver(bool);

impl Visit for ImplicitReceiver {
    fn expr(&mut self, expr: &mut Expr) -> Result<(), Diagnostic> {
        self.0 |= matches!(expr.kind, ExprKind::Field { receiver: None, .. })
            || matches!(&expr.kind, ExprKind::Name(path) if path.as_slice() == [RECEIVER]);
        visit::walk_expr(self, expr)
    }
}

fn nominal(ty: &ast::Type) -> Option<(String, &[ast::Type])> {
    match ty {
        ast::Type::Named { path, args } => Some((path.join("::"), args)),
        _ => None,
    }
}

fn base_name(name: &str) -> &str {
    name.split_once('<').map_or(name, |(base, _)| base)
}

fn record_returns(function: &Function) -> impl Iterator<Item = &[(String, Expr)]> {
    function
        .body
        .tail
        .iter()
        .map(Box::as_ref)
        .chain(
            function
                .body
                .statements
                .iter()
                .filter_map(|stmt| match stmt {
                    Stmt::Return(Some(expr)) => Some(expr),
                    _ => None,
                }),
        )
        .filter_map(|expr| match &expr.kind {
            ExprKind::Record { fields } => Some(fields.as_slice()),
            _ => None,
        })
}

fn problem(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(origin(), message)
}
