//! Nominal capability contracts are checked before methods lower to ordinary calls.
use super::{
    SourceLocations,
    enums::EnumDefinitions,
    records::{Records, base_name, method_key},
};
use crate::diagnostic::{Diagnostic, Span};
use crate::ir::Type;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use vita_parser::ast::{self, ClassRef, Function, Item};

#[derive(Default)]
pub(super) struct Classes {
    signatures: BTreeMap<String, BTreeMap<String, Function>>,
    memberships: BTreeSet<(String, String)>,
    methods: BTreeMap<(String, String), Vec<String>>,
    pub implementation_methods: BTreeMap<String, String>,
    default_modules: BTreeMap<String, Option<usize>>,
}

impl Classes {
    pub fn collect(items: &mut Vec<Item>, locations: &SourceLocations) -> Result<Self, Diagnostic> {
        let mut classes = Self::default();
        let types: BTreeSet<_> = items
            .iter()
            .filter_map(|i| match i {
                Item::Struct { name, .. } | Item::Enum { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        let mut remaining = Vec::with_capacity(items.len());
        for item in std::mem::take(items) {
            let Item::Class {
                name,
                span,
                methods,
                public,
            } = item
            else {
                remaining.push(item);
                continue;
            };
            let site = locations.span(span.start);
            if super::supported_scalar(&name).is_some()
                || types.contains(&name)
                || classes.signatures.contains_key(&name)
            {
                return Err(Diagnostic::new(
                    site,
                    format!("duplicate or reserved class name `{name}`"),
                ));
            }
            let mut signatures = BTreeMap::new();
            for mut method in methods {
                method.public = public;
                let site = method.source.map_or(site, |s| locations.span(s.name.start));
                if !method.generics.is_empty() {
                    return Err(Diagnostic::new(
                        site,
                        "generic class method signatures are not supported",
                    ));
                }
                let mut params = BTreeSet::new();
                for p in &method.params {
                    if !params.insert(&p.name) || p.ty.is_none() {
                        return Err(Diagnostic::new(
                            site,
                            format!(
                                "class method `{}::{}` needs distinct, typed parameters",
                                name, method.name
                            ),
                        ));
                    }
                }
                let key = method.name.clone();
                if signatures.insert(key.clone(), method).is_some() {
                    return Err(Diagnostic::new(
                        site,
                        format!("duplicate class method `{name}::{key}`"),
                    ));
                }
            }
            classes.signatures.insert(name, signatures);
        }
        *items = remaining;
        for item in items {
            match item {
                Item::Impl {
                    capability,
                    target,
                    methods,
                    ..
                } => {
                    if let Some(class) = capability {
                        let ast::Type::Named { path, .. } = target else {
                            unreachable!("parser produces a named impl target")
                        };
                        classes.check_impl(&path.join("::"), class, methods, locations)?;
                    }
                    for m in methods {
                        classes.validate_bounds(m, locations)?;
                    }
                }
                Item::Function(f) => classes.validate_bounds(f, locations)?,
                _ => {}
            }
        }
        Ok(classes)
    }

    fn validate_bounds(&self, f: &Function, locations: &SourceLocations) -> Result<(), Diagnostic> {
        for (_, bound) in &f.bounds {
            let class = bound.path.join("::");
            if !self.signatures.contains_key(&class) {
                return Err(Diagnostic::new(
                    locations.span(bound.span.start),
                    format!("unknown class `{class}`"),
                ));
            }
        }
        Ok(())
    }

    fn check_impl(
        &mut self,
        record: &str,
        class: &ClassRef,
        methods: &mut Vec<Function>,
        locations: &SourceLocations,
    ) -> Result<(), Diagnostic> {
        let site = locations.span(class.span.start);
        let class = class.path.join("::");
        let required = self
            .signatures
            .get(&class)
            .ok_or_else(|| Diagnostic::new(site, format!("unknown class `{class}`")))?;
        if !self.memberships.insert((record.into(), class.clone())) {
            return Err(Diagnostic::new(
                site,
                format!("duplicate impl `{record}: {class}`"),
            ));
        }
        let mut provided = BTreeSet::new();
        for method in methods.iter_mut() {
            let name = &method.name;
            let method_site = method.source.map_or(site, |s| locations.span(s.name.start));
            let error = |msg: String| Diagnostic::new(method_site, msg);
            let signature = required
                .get(name)
                .ok_or_else(|| error(format!("class `{class}` has no method `{name}`")))?;
            method.public |= signature.public;
            if !provided.insert(name.clone()) {
                return Err(error(format!("duplicate method `{class}::{name}`")));
            }
            if !method.generics.is_empty() || method.params.len() != signature.params.len() {
                return Err(error(format!("signature mismatch for `{class}::{name}`")));
            }
            let names: HashMap<_, _> = signature
                .params
                .iter()
                .zip(&method.params)
                .map(|(a, b)| (a.name.clone(), b.name.clone()))
                .collect();
            let specialize = |mut ty: ast::Type| {
                let mut current = &mut ty;
                while let ast::Type::Array { element, len } = current {
                    if let Some(ast::ArrayLength::Binding(e)) = len
                        && let ast::ExprKind::Name(path) = &mut e.kind
                        && let [name] = path.as_mut_slice()
                        && let Some(actual) = names.get(name)
                    {
                        name.clone_from(actual);
                    }
                    current = element;
                }
                ty
            };
            for (index, (param, required)) in
                method.params.iter_mut().zip(&signature.params).enumerate()
            {
                if param.ty.is_some() && param.variadic.is_some() != required.variadic.is_some() {
                    return Err(error(format!(
                        "variadic parameter mismatch for `{class}::{name}`"
                    )));
                }
                if let Some(contract) = &required.variadic {
                    let inherits_mapping = param
                        .variadic
                        .as_ref()
                        .is_none_or(|pack| pack.mapping.is_none());
                    let pack = param.variadic.get_or_insert_with(|| contract.clone());
                    if inherits_mapping && contract.mapping.is_some() {
                        if pack.mapping.is_none() {
                            pack.mapping.clone_from(&contract.mapping);
                        }
                        pack.inherited_prefix = signature.params[..index]
                            .iter()
                            .map(|parameter| parameter.name.clone())
                            .collect();
                    }
                }
                let required = required.ty.clone().map(specialize);
                if param.ty.is_some() && param.ty != required {
                    return Err(error(format!(
                        "parameter type mismatch for `{class}::{name}`"
                    )));
                }
                param.ty = required;
            }
            let result = specialize(signature.return_type.clone().unwrap_or(ast::Type::Unit));
            if method.return_type.as_ref().is_some_and(|ty| ty != &result) {
                return Err(error(format!("return type mismatch for `{class}::{name}`")));
            }
            method.return_type = Some(result);
        }
        for (name, signature) in required {
            let key = method_key(record, &format!("{class}::{name}"));
            if !provided.contains(name) {
                if !signature.source.is_some_and(|s| s.has_body) {
                    return Err(Diagnostic::new(
                        site,
                        format!("impl `{record}: {class}` is missing method `{name}`"),
                    ));
                }
                let mut default = signature.clone();
                default.return_type.get_or_insert(ast::Type::Unit);
                methods.push(default);
                self.default_modules
                    .insert(key.clone(), crate::redesign_prepare::module_of(&class));
            }
            self.methods
                .entry((record.into(), name.clone()))
                .or_default()
                .push(class.clone());
            self.implementation_methods.insert(key, class.clone());
        }
        Ok(())
    }

    pub fn validate_types(
        &self,
        records: &Records,
        enums: &EnumDefinitions,
        locations: &SourceLocations,
    ) -> Result<(), Diagnostic> {
        for methods in self.signatures.values() {
            for m in methods.values() {
                let site = m
                    .source
                    .map_or_else(super::origin, |s| locations.span(s.name.start));
                for t in m
                    .params
                    .iter()
                    .filter_map(|p| p.ty.as_ref())
                    .chain(m.return_type.as_ref())
                {
                    let mut axis = t;
                    while let ast::Type::Array { element, len } = axis {
                        if let Some(ast::ArrayLength::Binding(bound)) = len
                            && let ast::ExprKind::Name(path) = &bound.kind
                            && !m.params.iter().any(|p| path.as_slice() == [p.name.as_str()]
                                && matches!(&p.ty, Some(ast::Type::Named {path, args}) if path == &["usize"] && args.is_empty())) {
                            return Err(Diagnostic::new(locations.span(bound.span.start), "array length must name a usize parameter"));
                        }
                        axis = element;
                    }
                    enums.resolve(
                        records,
                        &super::dimensions::binding_layout(t),
                        &HashMap::new(),
                        &mut Vec::new(),
                        site,
                    )?;
                }
            }
        }
        Ok(())
    }

    // A default can call the implementing record's overrides through its own contract.
    pub fn default_can_call(&self, caller: &str, callee: &str) -> bool {
        self.default_modules.contains_key(caller)
            && self.implementation_methods.contains_key(callee)
            && caller.rsplit_once("::").map(|(owner, _)| owner)
                == callee.rsplit_once("::").map(|(owner, _)| owner)
    }

    pub fn body_module(&self, method: &str) -> Option<usize> {
        self.default_modules
            .get(method)
            .copied()
            .unwrap_or_else(|| crate::redesign_prepare::module_of(method))
    }

    pub(super) fn contains_class(&self, name: &str) -> bool {
        self.signatures.contains_key(name)
    }

    pub(super) fn implements(&self, ty: &Type, class: &str) -> bool {
        matches!(ty, Type::CellRecord { name, .. } | Type::CellNominal(name)
            if self.memberships.contains(&(base_name(name).into(), class.into())))
    }

    pub fn has_method(&self, class: &str, method: &str) -> bool {
        self.signatures
            .get(class)
            .is_some_and(|methods| methods.contains_key(method))
    }

    pub fn candidates(&self, record: &str, method: &str) -> &[String] {
        self.methods
            .get(&(base_name(record).into(), method.into()))
            .map_or(&[], Vec::as_slice)
    }

    pub fn check_bounds(
        &self,
        function: &Function,
        generics: &HashMap<String, Type>,
        span: Span,
    ) -> Result<(), Diagnostic> {
        for (param, bound) in &function.bounds {
            let class = bound.path.join("::");
            let ty = generics.get(param).ok_or_else(|| {
                Diagnostic::new(
                    span,
                    format!("could not infer bounded type parameter `{param}`"),
                )
            })?;
            if !self.implements(ty, &class) {
                return Err(Diagnostic::new(
                    span,
                    format!("type `{ty}` does not implement class `{class}`"),
                ));
            }
        }
        Ok(())
    }
}
