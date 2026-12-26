use super::{enums::EnumDefinitions, origin};
use crate::diagnostic::{Diagnostic, Span};
use crate::ir::Type;
use crate::redesign_prepare::visit::{self, Visit};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use vita_parser::ast::{self, Expr, ExprKind, Function, Item, Literal, Param, Stmt};

pub(super) const RECEIVER: &str = "#receiver";
pub(super) const SCALAR_METHOD: &str = "#scalar-method:";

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
    text_methods: HashMap<String, String>,
    layouts: RefCell<HashMap<String, Layout>>,
}

struct Declaration {
    parameters: Vec<String>,
    fields: Vec<Param>,
}

struct Layout {
    arguments: Vec<Type>,
    ty: Type,
    productive: bool,
    validated: bool,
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
                ..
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
        let mut text_methods = HashMap::new();
        for item in std::mem::take(items) {
            let Item::Impl {
                target,
                generics,
                mut methods,
                capability,
            } = item
            else {
                output.push(item);
                continue;
            };
            let Some((name, arguments)) = nominal(&target) else {
                return Err(problem("an impl target must be a named record type"));
            };
            if name == "str" && arguments.is_empty() && capability.is_none() {
                for mut method in methods {
                    let member = method
                        .name
                        .rsplit('.')
                        .next()
                        .expect("nonempty method name");
                    if matches!(
                        member,
                        "trim"
                            | "lower"
                            | "upper"
                            | "contains"
                            | "check_offset"
                            | "byte_at"
                            | "byte_len"
                            | "char_count"
                    ) {
                        return Err(problem(format!(
                            "cannot redeclare built-in str method `{member}`"
                        )));
                    }
                    let symbol = format!("{SCALAR_METHOD}{}", method.name);
                    if text_methods
                        .insert(member.to_owned(), symbol.clone())
                        .is_some()
                    {
                        return Err(problem(format!("duplicate str method `{member}`")));
                    }
                    method.name = symbol;
                    method.params.insert(
                        0,
                        Param {
                            name: RECEIVER.into(),
                            name_span: None,
                            variadic: None,
                            ty: Some(target.clone()),
                        },
                    );
                    output.push(Item::Function(method));
                }
                continue;
            }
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
                scan.function(&mut method)?;
                let instance = capability.is_some() || scan.0 || name.starts_with("#closure");
                if !instance && record_returns(&method, &target).next().is_some() {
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
                // Receiver-independent bodies also keep their Type::method entry point.
                if !instance {
                    let mut associated = method.clone();
                    associated.name = static_key(&name, &method.name);
                    output.push(Item::Function(associated));
                }
                method.name = {
                    let receiver_type = (!name.starts_with("#closure")).then(|| target.clone());
                    method.params.insert(
                        0,
                        Param {
                            name: RECEIVER.to_string(),
                            name_span: None,
                            variadic: None,
                            ty: receiver_type,
                        },
                    );
                    let name_in_impl = match &capability {
                        Some(class) => format!("{}::{}", class.path.join("::"), method.name),
                        None => method.name.clone(),
                    };
                    method_key(&name, &name_in_impl)
                };
                output.push(Item::Function(method));
            }
        }
        *items = output;

        let records = Self {
            declarations,
            constructors,
            text_methods,
            layouts: RefCell::default(),
        };
        for name in &declaration_order {
            let arguments = validation_arguments(name, &records.declarations[name].parameters);
            records.instantiate(enums, name, &arguments, &mut Vec::new(), origin())?;
        }
        Ok(records)
    }

    pub(super) fn text_method(&self, name: &str) -> Option<&str> {
        self.text_methods.get(name).map(String::as_str)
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
            arguments.entry(parameter.to_string()).or_insert_with(|| {
                super::source_type(self.expand_edge(actual).as_ref().unwrap_or(actual))
            });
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

    // Unfold a backedge only when a value needs its layout. The fields of the
    // resulting record or enum keep their own edges, so the type stays finite.
    pub(super) fn expand_edge(&self, ty: &Type) -> Option<Type> {
        match ty {
            Type::CellNominal(name) => Some(self.layouts.borrow()[name].ty.clone()),
            Type::CellArray(element, length) => self
                .expand_edge(element)
                .map(|inner| Type::CellArray(Box::new(inner), *length)),
            _ => None,
        }
    }

    fn type_arguments(&self, ty: &Type, base: &str) -> Option<Vec<Type>> {
        let name = match ty {
            Type::CellRecord { name, .. }
            | Type::CellEnum { name, .. }
            | Type::CellNominal(name) => name,
            _ => return None,
        };
        if base_name(name) != base {
            return None;
        }
        self.layouts
            .borrow()
            .get(name)
            .map(|layout| layout.arguments.clone())
    }

    pub(super) fn existing_layout(&self, name: &str, active: &[String]) -> Option<Type> {
        if active.iter().any(|entry| entry == name) {
            return Some(Type::CellNominal(name.to_owned()));
        }
        self.layouts
            .borrow()
            .get(name)
            .map(|layout| layout.ty.clone())
    }

    pub(super) fn finish_layout(
        &self,
        name: String,
        arguments: &[Type],
        ty: Result<Type, Diagnostic>,
        active: &[String],
        span: Span,
    ) -> Result<Type, Diagnostic> {
        let mut layouts = self.layouts.borrow_mut();
        let ty = match ty {
            Ok(ty) => ty,
            Err(error) => {
                if active.is_empty() {
                    layouts.retain(|_, layout| layout.validated);
                }
                return Err(error);
            }
        };
        layouts.insert(
            name.clone(),
            Layout {
                arguments: arguments.to_vec(),
                ty: ty.clone(),
                productive: false,
                validated: false,
            },
        );
        if active.is_empty() {
            // A backedge is productive only after some finite constructor on its
            // cycle is known to be productive.
            loop {
                let newly_productive = layouts
                    .iter()
                    .filter(|(_, layout)| !layout.productive && productive(&layout.ty, &layouts))
                    .map(|(name, _)| name.clone())
                    .collect::<Vec<_>>();
                if newly_productive.is_empty() {
                    break;
                }
                for name in newly_productive {
                    layouts.get_mut(&name).expect("existing layout").productive = true;
                }
            }
            let blocked = layouts
                .get_key_value(&name)
                .filter(|(_, layout)| !layout.productive)
                .or_else(|| {
                    layouts
                        .iter()
                        .filter(|(_, layout)| !layout.productive)
                        .min_by_key(|(name, _)| *name)
                });
            if let Some((name, layout)) = blocked {
                let kind = if matches!(layout.ty, Type::CellRecord { .. }) {
                    "record"
                } else {
                    "enum"
                };
                let error = Diagnostic::new(
                    span,
                    format!("recursive {kind} `{name}` has no finite value"),
                );
                layouts.retain(|_, layout| layout.validated);
                return Err(error);
            }
            for layout in layouts.values_mut() {
                layout.validated = true;
            }
        }
        Ok(ty)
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
        let name = super::enums::instance_name(base, arguments);
        if let Some(ty) = self.existing_layout(&name, active) {
            return Ok(ty);
        }
        check_layout_growth(base, &name, active, span)?;
        let parameters = declaration
            .parameters
            .iter()
            .cloned()
            .zip(arguments.iter().cloned())
            .collect();
        active.push(name.clone());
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
                        | Type::CellNominal(_)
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
        let ty = fields.map(|fields| Type::CellRecord {
            name: name.clone(),
            fields,
        });
        self.finish_layout(name, arguments, ty, active, span)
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
            for fields in record_returns(
                constructor,
                constructor
                    .return_type
                    .as_ref()
                    .expect("constructor result"),
            ) {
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
                    Literal::Float(text) => ["bf16", "f16", "f32", "f64", "f128"]
                        .into_iter()
                        .find(|suffix| text.ends_with(suffix))
                        .unwrap_or("f32"),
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
                ty.map(|ty| {
                    enums.resolve(
                        self,
                        &super::dimensions::binding_layout(ty),
                        &HashMap::new(),
                        active,
                        origin(),
                    )
                })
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
            ExprKind::ArrayRepeat { value, count } => self
                .infer_expr(enums, active, value, parameters)?
                .map(|t| super::array_type(t, super::constant_array_length(count), origin()))
                .transpose(),
            _ => Ok(None),
        }
    }
}

pub(super) fn check_layout_growth(
    base: &str,
    name: &str,
    active: &[String],
    span: Span,
) -> Result<(), Diagnostic> {
    // The instance name records every nested nominal argument and every array
    // axis. Bound increasing recursive shapes before copying their layouts.
    let constructors = |name: &str| name.bytes().filter(|&c| c == b'<' || c == b'[').count();
    let count = constructors(name);
    if active
        .iter()
        .any(|entry| base_name(entry) == base && constructors(entry) < count)
        || active.len() >= 64
    {
        return Err(type_layout_limit(base, active, span));
    }
    Ok(())
}

fn type_layout_limit(base: &str, active: &[String], span: Span) -> Diagnostic {
    let mut bases = HashSet::new();
    let recursive = active
        .iter()
        .map(|name| base_name(name))
        .chain(std::iter::once(base))
        .any(|name| !bases.insert(name));
    let message = if recursive {
        format!("expanding recursive type arguments for `{base}` exceed the compiler limit")
    } else {
        format!("type layout for `{base}` exceeds the compiler limit")
    };
    Diagnostic::new(span, message)
}

pub(super) fn validation_arguments(base: &str, parameters: &[String]) -> Vec<Type> {
    parameters
        .iter()
        .map(|parameter| Type::CellRecord {
            name: format!("#parameter:{base}:{parameter}"),
            fields: Vec::new(),
        })
        .collect()
}

fn productive(ty: &Type, layouts: &HashMap<String, Layout>) -> bool {
    match ty {
        Type::CellNominal(name) => layouts[name].productive,
        Type::CellRecord { fields, .. } => fields.iter().all(|(_, ty)| productive(ty, layouts)),
        Type::CellEnum { variants, .. } => variants
            .iter()
            .any(|(_, ty)| ty.as_ref().is_none_or(|ty| productive(ty, layouts))),
        Type::CellArray(element, Some(1..)) => productive(element, layouts),
        _ => true,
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

pub(super) fn base_name(name: &str) -> &str {
    name.split_once('<').map_or(name, |(base, _)| base)
}

fn record_returns<'a>(
    function: &'a Function,
    target: &'a ast::Type,
) -> impl Iterator<Item = &'a [(String, Expr)]> {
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
        .filter_map(move |expr| match &expr.kind {
            ExprKind::Record { ty, fields } if ty.as_ref().is_none_or(|t| t == target) => {
                Some(fields.as_slice())
            }
            _ => None,
        })
}

fn problem(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(origin(), message)
}
