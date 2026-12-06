// Index the linked source AST before closure lifting or specialization rewrites names.
// Imported functions already carry the linker's module identity at this point.
use super::{Location, visit};
use crate::{EditorDeclaration, EditorDiagnostic, EditorSymbol, EditorTarget};
use std::{collections::HashMap, path::Path, sync::Arc};
use visit::Visit;
use vita_core::diagnostic::Diagnostic;
use vita_parser::ast::{self, *};

// Import destinations come from the loader, including Venus aliases and re-exports.
// Built-in imports have their declarations in the compiler's module registry.
pub(super) fn import_symbol(
    path: &[String],
    span: Span,
    exports: &super::Exports,
    module: Option<&super::ModuleIdentity>,
    loader: &super::Loader<'_>,
) -> Option<EditorSymbol> {
    let installed = || {
        std::env::current_exe()
            .ok()?
            .parent()?
            .parent()
            .map(|p| p.join("share/vita"))
    };
    let (file, start, end) = match module {
        Some(super::ModuleIdentity::File(file)) => (file.clone(), 0, 0),
        Some(super::ModuleIdentity::Embedded { name, .. }) => {
            let installed_file = installed().map(|dir| dir.join(name));
            let file = installed_file.filter(|p| p.is_file()).or_else(|| {
                super::RUNTIME_SOURCES
                    .iter()
                    .find(|(key, _, _)| key == name)
                    .map(|(_, disk, _)| std::path::PathBuf::from(disk))
                    .filter(|p| p.is_file())
            })?;
            (file, 0, 0)
        }
        None => {
            let registry = Path::new("src/redesign_prepare/modules.rs");
            let checkout = loader
                .stdlib
                .as_deref()
                .and_then(Path::parent)
                .map(|root| root.join(registry));
            let packaged = installed().map(|root| root.join("compiler").join(registry));
            let file = [
                checkout,
                packaged,
                Some(Path::new(env!("CARGO_MANIFEST_DIR")).join(registry)),
            ]
            .into_iter()
            .flatten()
            .find(|file| file.is_file())?;
            let source = std::fs::read_to_string(&file).ok()?;
            let anchor = format!("{path:?}");
            let end = source.find(&anchor)? + anchor.len() - 2;
            (file, end - path.last()?.len(), end)
        }
    };
    let mut details = Vec::new();
    if let Some(module) = module {
        let source = match module {
            super::ModuleIdentity::Embedded { source, .. } => Some(*source),
            super::ModuleIdentity::File(file) => loader
                .locations
                .iter()
                .position(|loc| &loc.path == file)
                .map(|i| {
                    let end = loader
                        .locations
                        .get(i + 1)
                        .map_or(loader.source.len(), |next| next.start - 1);
                    &loader.source[loader.locations[i].start..end]
                }),
        };
        if let Some(source) = source {
            let docs = source
                .trim_start()
                .lines()
                .map_while(|line| line.trim_start().strip_prefix("//!"))
                .map(str::trim)
                .collect::<Vec<_>>()
                .join("\n");
            if !docs.is_empty() {
                details.push(docs);
            }
        }
    }
    details.push(format!("File: {}", file.display()));
    let mut types: Vec<_> = exports
        .types
        .keys()
        .filter(|name| !exports.classes.contains_key(*name))
        .map(String::as_str)
        .collect();
    let mut functions = Vec::new();
    for (name, symbol) in &exports.functions {
        if symbol == "#octets" {
            types.push(name);
        } else {
            functions.push(name.as_str());
        }
    }
    for (group, names) in [
        ("Types", types),
        (
            "Classes",
            exports.classes.keys().map(String::as_str).collect(),
        ),
        ("Functions", functions),
    ] {
        if !names.is_empty() {
            details.push(format!("{group}: {}", names.join(", ")));
        }
    }
    Some(EditorSymbol {
        start: span.start,
        end: span.end,
        declaration: Arc::new(EditorDeclaration {
            label: format!("module {}", path.join("::")),
            documentation: details.join("\n"),
            variable: false,
            target: EditorTarget::Source {
                path: file,
                start,
                end,
            },
        }),
    })
}

type Decl = Arc<EditorDeclaration>;

pub(super) struct Index<'a> {
    source: &'a str,
    end: usize,
    files: &'a [Location],
    symbols: &'a mut Vec<EditorSymbol>,
    functions: HashMap<String, Decl>,
    by_offset: HashMap<usize, Decl>,
    scopes: Vec<HashMap<String, Decl>>,
}

impl<'a> Index<'a> {
    pub(super) fn new(
        source: &'a str,
        end: usize,
        files: &'a [Location],
        symbols: &'a mut Vec<EditorSymbol>,
    ) -> Self {
        Self {
            source,
            end,
            files,
            symbols,
            functions: HashMap::new(),
            by_offset: HashMap::new(),
            scopes: Vec::new(),
        }
    }

    pub(super) fn abi(&mut self, module: &vita_codegen::bootstrap::modules::Module, path: &Path) {
        let Some(root) = path.ancestors().nth(3) else {
            return;
        };
        for (name, args, result) in module.bindings() {
            let params = args
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            self.functions.insert(
                (*name).into(),
                Arc::new(EditorDeclaration {
                    label: format!("fn {name}({params}) -> {result}"),
                    documentation: "Native bootstrap ABI function.".into(),
                    variable: false,
                    target: EditorTarget::Native {
                        checkout: root.to_owned(),
                        name: (*name).into(),
                    },
                }),
            );
        }
    }

    fn decl(&self, span: Span, label: String, header: usize, variable: bool) -> Decl {
        let file = &self.files[self.files.partition_point(|f| f.start <= span.start) - 1];
        let before = &self.source[file.start..header];
        let documentation = before
            .rsplit_once('\n')
            .filter(|(_, line)| line.trim().is_empty())
            .map(|(before, _)| {
                let mut lines: Vec<_> = before
                    .lines()
                    .rev()
                    .map_while(|line| {
                        line.trim_start()
                            .strip_prefix("//")
                            .map(|s| s.trim_start_matches('/').trim())
                    })
                    .collect();
                lines.reverse();
                lines.join("\n")
            })
            .unwrap_or_default();
        Arc::new(EditorDeclaration {
            label,
            documentation,
            variable,
            target: EditorTarget::Source {
                path: file.path.clone(),
                start: span.start - file.start,
                end: span.end - file.start,
            },
        })
    }

    fn hit(&mut self, span: Span, declaration: Decl) {
        if span.start < span.end && span.end <= self.end {
            self.symbols.push(EditorSymbol {
                start: span.start,
                end: span.end,
                declaration,
            });
        }
    }

    fn function_decl(&mut self, function: &Function, free: bool) {
        let Some(site) = function.source else { return };
        let signature = self.source[site.header.start..site.header.end].to_owned();
        let decl = self.decl(site.name, signature, site.header.start, false);
        self.hit(site.name, decl.clone());
        self.by_offset.insert(site.name.start, decl.clone());
        if free {
            self.functions.insert(function.name.clone(), decl);
        }
    }

    pub(super) fn collect(&mut self, program: &mut Program) -> Result<(), EditorDiagnostic> {
        for item in &program.items {
            match item {
                Item::Function(f) => self.function_decl(f, true),
                Item::Impl { methods, .. } | Item::Class { methods, .. } => {
                    for f in methods {
                        self.function_decl(f, false);
                    }
                }
                _ => {}
            }
        }
        let mut visit = |this: &mut Self| -> Result<(), Diagnostic> {
            for item in &mut program.items {
                match item {
                    Item::Function(f) => this.function(f)?,
                    Item::Impl { methods, .. } | Item::Class { methods, .. } => {
                        for f in methods {
                            this.function(f)?;
                        }
                    }
                    _ => {}
                }
            }
            this.block(&mut program.body)
        };
        visit(self).map_err(|e| EditorDiagnostic {
            path: self.files[0].path.clone(),
            start: 0,
            end: 0,
            message: e.message,
        })
    }

    fn bind(&mut self, name: &str, span: Span, prefix: &str, ty: Option<&ast::Type>) {
        let spelling = &self.source[span.start..span.end];
        let mut label = format!("{prefix}{spelling}");
        if let Some(ty) = ty {
            label.push_str(": ");
            label.push_str(&type_name(ty));
        }
        let header = if prefix == "$" {
            self.source[..span.start]
                .trim_end()
                .strip_suffix('$')
                .map_or(span.start, str::len)
        } else {
            span.start
        };
        let decl = self.decl(span, label, header, true);
        self.hit(span, decl.clone());
        self.scopes
            .last_mut()
            .expect("binding scope")
            .insert(name.to_owned(), decl);
    }

    fn param_binding(&mut self, p: &Param) {
        if let Some(span) = p.name_span {
            let pack = p
                .variadic
                .as_ref()
                .and(p.ty.as_ref())
                .map(|element| ast::Type::Array {
                    element: Box::new(element.clone()),
                    len: None,
                });
            self.bind(&p.name, span, "parameter ", pack.as_ref().or(p.ty.as_ref()));
        }
    }

    fn last_name(&self, span: Span) -> Option<Span> {
        let text = self
            .source
            .get(span.start..span.end)?
            .trim_end_matches(|c: char| c == ')' || c.is_whitespace());
        let end = span.start + text.len();
        let start = span.start
            + text
                .trim_end_matches(|c: char| c == '_' || c.is_ascii_alphanumeric())
                .len();
        (start < end).then_some(Span { start, end })
    }

    pub(super) fn resolved_calls(&mut self, calls: Vec<(Span, usize)>) {
        // Multiple specializations of a generic call site can select different methods.
        let mut unique = HashMap::new();
        for (call, target) in calls {
            if call.end > self.end {
                continue;
            }
            let Some(name) = self.last_name(call) else {
                continue;
            };
            let spelling = &self.source[name.start..name.end];
            let target_name = self.source[target..]
                .split(|c: char| c != '_' && !c.is_ascii_alphanumeric())
                .next();
            if target_name != Some(spelling) {
                continue;
            }
            unique
                .entry((name.start, name.end))
                .and_modify(|old| {
                    if *old != Some(target) {
                        *old = None;
                    }
                })
                .or_insert(Some(target));
        }
        for ((start, end), target) in unique {
            if let Some(decl) = target.and_then(|t| self.by_offset.get(&t)).cloned() {
                self.hit(Span { start, end }, decl);
            }
        }
    }
}

fn type_name(ty: &ast::Type) -> String {
    match ty {
        ast::Type::Unit => "()".into(),
        ast::Type::Array { .. } => {
            let mut element = ty;
            let mut dimensions = String::new();
            while let ast::Type::Array {
                element: inner,
                len,
            } = element
            {
                dimensions.push('[');
                if let Some(len) = len {
                    match len {
                        ast::ArrayLength::Fixed(len) => dimensions.push_str(&len.to_string()),
                        ast::ArrayLength::Binding(value) => match &value.kind {
                            ExprKind::Name(path) => dimensions
                                .push_str(path.last().unwrap().rsplit('.').next().unwrap()),
                            ExprKind::Field { name, .. } => dimensions.push_str(name),
                            _ => unreachable!("array length binding"),
                        },
                    }
                }
                dimensions.push(']');
                element = inner;
            }
            format!("{}{dimensions}", type_name(element))
        }
        ast::Type::Named { path, args } => {
            let name = path
                .iter()
                .map(|s| s.rsplit('.').next().unwrap_or(s))
                .collect::<Vec<_>>()
                .join("::");
            if args.is_empty() {
                name
            } else {
                format!(
                    "{name}<{}>",
                    args.iter().map(type_name).collect::<Vec<_>>().join(", ")
                )
            }
        }
    }
}

impl Visit for Index<'_> {
    fn function(&mut self, f: &mut Function) -> Result<(), Diagnostic> {
        if f.source.is_none_or(|s| s.name.end > self.end) {
            return Ok(());
        }
        self.scopes.push(HashMap::new());
        for p in &f.params {
            self.param_binding(p);
        }
        for t in f
            .params
            .iter_mut()
            .filter_map(|p| p.ty.as_mut())
            .chain(f.return_type.as_mut())
        {
            self.ty(t)?;
        }
        for arm in f
            .params
            .iter_mut()
            .filter_map(|p| p.variadic.as_mut()?.mapping.as_mut())
            .flatten()
        {
            self.scopes.push(HashMap::new());
            if let Some((name, span)) = &arm.binding {
                self.bind(name, *span, "", None);
            }
            self.expr(&mut arm.body)?;
            self.scopes.pop();
        }
        self.block(&mut f.body)?;
        self.scopes.pop();
        Ok(())
    }
    fn block(&mut self, block: &mut Block) -> Result<(), Diagnostic> {
        self.scopes.push(HashMap::new());
        for stmt in &mut block.statements {
            match stmt {
                Stmt::Bind {
                    name,
                    name_span,
                    value,
                    ty,
                } => {
                    if let Some(ty) = ty {
                        self.ty(ty)?;
                    }
                    self.expr(value)?;
                    self.bind(name, *name_span, "$", ty.as_ref());
                }
                Stmt::Loop {
                    header:
                        LoopHeader::Each {
                            iterable,
                            name,
                            name_span,
                        },
                    body,
                } => {
                    self.expr(iterable)?;
                    self.scopes.push(HashMap::new());
                    self.bind(name, *name_span, "$", None);
                    self.block(body)?;
                    self.scopes.pop();
                }
                other => visit::walk_stmt(self, other)?,
            }
        }
        if let Some(tail) = &mut block.tail {
            self.expr(tail)?;
        }
        self.scopes.pop();
        Ok(())
    }
    fn expr(&mut self, expr: &mut Expr) -> Result<(), Diagnostic> {
        match &mut expr.kind {
            ExprKind::Name(path) => {
                if let [name] = path.as_slice()
                    && let Some(decl) = self
                        .scopes
                        .iter()
                        .rev()
                        .find_map(|s| s.get(name))
                        .or_else(|| self.functions.get(name))
                        .cloned()
                    && let Some(span) = self.last_name(expr.span)
                {
                    self.hit(span, decl);
                }
            }
            ExprKind::Lambda { params, body } => {
                self.scopes.push(HashMap::new());
                for p in params {
                    self.param_binding(p);
                }
                self.expr(body)?;
                self.scopes.pop();
            }
            ExprKind::Match { subjects, cases } => {
                for subject in subjects {
                    self.expr(subject)?;
                }
                for case in cases {
                    self.scopes.push(HashMap::new());
                    for column in &case.patterns {
                        if let Pattern::Variant {
                            payload: Some(name),
                            payload_span: Some(span),
                            ..
                        } = &column[0]
                        {
                            self.bind(name, *span, "$", None);
                        }
                    }
                    self.expr(&mut case.body)?;
                    self.scopes.pop();
                }
            }
            _ => visit::walk_expr(self, expr)?,
        }
        Ok(())
    }
}
