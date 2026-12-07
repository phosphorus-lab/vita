use super::PackageImports;
mod navigation;
use super::visit::{self, Visit};
use super::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
struct Exports {
    types: BTreeMap<String, String>,
    functions: BTreeMap<String, String>,
    classes: BTreeMap<String, String>,
}
impl From<BTreeMap<String, String>> for Exports {
    fn from(functions: BTreeMap<String, String>) -> Self {
        Self {
            functions,
            types: BTreeMap::new(),
            classes: BTreeMap::new(),
        }
    }
}
type Imports = BTreeMap<String, Exports>;

fn time_abi_intrinsics() -> Exports {
    Exports::from(BTreeMap::from([
        ("clock_gettime".into(), super::CLOCK_GETTIME.into()),
        ("clock_nanosleep".into(), super::CLOCK_NANOSLEEP.into()),
        (
            "require_reading".into(),
            super::CLOCK_REQUIRE_READING.into(),
        ),
        ("require_range".into(), super::CLOCK_REQUIRE_RANGE.into()),
    ]))
}

fn ffi_intrinsics() -> [(String, String); 3] {
    [
        ("text".into(), super::C_TEXT.into()),
        ("read_buffer".into(), super::READ_BUFFER.into()),
        ("write_buffer".into(), super::WRITE_BUFFER.into()),
    ]
}

fn builtin(path: &[String], bundled: bool) -> Option<Exports> {
    if bundled && path == ["stdlib", "octets"] {
        let mut exports = BTreeMap::from([("Storage".into(), "#octets".into())]);
        for &(name, _, _, _) in crate::redesign::OCTET_INTRINSICS {
            exports.insert(name.to_owned(), format!("#octets.{name}"));
        }
        return Some(Exports::from(exports));
    }
    if bundled && path == ["stdlib", "storage"] {
        return Some(Exports::from(BTreeMap::from([
            ("copy".into(), super::STORAGE_COPY.into()),
            ("clone".into(), super::STORAGE_CLONE.into()),
            ("same".into(), super::STORAGE_SAME.into()),
        ])));
    }
    if bundled && path == ["stdlib", "host"] {
        return Some(Exports::from(BTreeMap::from([(
            "text".into(),
            super::HOST_TEXT.into(),
        )])));
    }
    if path == ["stdlib", "c"] {
        return Some(Exports::from(BTreeMap::from(ffi_intrinsics())));
    }
    (path == ["stdlib", "io"]).then(|| {
        Exports::from(BTreeMap::from([
            ("print".into(), "print".into()),
            ("write".into(), super::WRITE.into()),
            ("writeln".into(), super::WRITELN.into()),
            ("read".into(), super::READ.into()),
            ("readln".into(), super::READLN.into()),
        ]))
    })
}

fn imports(p: &Program) -> Vec<vita_parser::ast::ImportPath> {
    let mut result = Vec::new();
    for item in &p.items {
        if let Item::Import { paths, .. } = item {
            result.extend_from_slice(paths);
        }
    }
    result
}

fn forward_symbols(
    target: &mut BTreeMap<String, String>,
    source: &BTreeMap<String, String>,
) -> Result<(), Diagnostic> {
    for (name, symbol) in source {
        if target
            .insert(name.clone(), symbol.clone())
            .is_some_and(|old| old != *symbol)
        {
            return Err(problem(format!("conflicting public export `{name}`")));
        }
    }
    Ok(())
}

fn bind_import(map: &mut Imports, path: &[String], exports: Exports) -> Result<(), Diagnostic> {
    let name = path.last().ok_or_else(|| problem("empty import path"))?;
    if map.insert(name.clone(), exports).is_some() {
        return Err(problem(format!("duplicate import name `{name}`")));
    }
    Ok(())
}

struct Namespace {
    prefix: String,
    imports: Imports,
    types: BTreeSet<String>,
    classes: BTreeSet<String>,
    generics: Vec<String>,
    functions: BTreeSet<String>,
    offset: usize,
}

impl Namespace {
    fn apply(
        p: &mut Program,
        prefix: String,
        imports: Imports,
        offset: usize,
    ) -> Result<Exports, Diagnostic> {
        let mut this = Self {
            prefix,
            imports,
            types: BTreeSet::new(),
            classes: BTreeSet::new(),
            generics: Vec::new(),
            functions: BTreeSet::new(),
            offset,
        };
        for item in &p.items {
            if let Item::Class { name, .. } = item {
                this.classes.insert(name.clone());
            }
            let name = match item {
                Item::Struct { name, .. } | Item::Enum { name, .. } | Item::Class { name, .. } => {
                    this.types.insert(name.clone());
                    name
                }
                Item::Function(f) => {
                    this.functions.insert(f.name.clone());
                    &f.name
                }
                _ => continue,
            };
            if this.imports.contains_key(name) {
                return Err(problem(format!(
                    "import conflicts with declaration `{name}`"
                )));
            }
        }
        let mut exports = BTreeMap::new();
        let mut public_types = BTreeMap::new();
        let mut public_classes = BTreeMap::new();
        for item in &mut p.items {
            match item {
                Item::Function(f) => {
                    if f.public {
                        exports.insert(
                            f.name.clone(),
                            format!("{}{name}", this.prefix, name = f.name),
                        );
                    }
                    this.binding(&mut f.name);
                    this.function(f)?;
                }
                Item::Class {
                    public,
                    name,
                    span,
                    methods,
                } => {
                    if *public {
                        public_classes.insert(name.clone(), format!("{}{name}", this.prefix));
                    }
                    this.binding(name);
                    this.source_span(span);
                    for method in methods {
                        this.function(method)?;
                    }
                }
                Item::Struct {
                    public,
                    name,
                    fields,
                    generics,
                } => {
                    if *public {
                        public_types.insert(name.clone(), format!("{}{name}", this.prefix));
                    }
                    this.generics.clone_from(generics);
                    this.binding(name);
                    for field in fields {
                        if let Some(ty) = &mut field.ty {
                            this.ty(ty)?;
                        }
                    }
                }
                Item::Enum {
                    public,
                    name,
                    variants,
                    generics,
                } => {
                    if *public {
                        public_types.insert(name.clone(), format!("{}{name}", this.prefix));
                    }
                    this.generics.clone_from(generics);
                    this.binding(name);
                    for ty in variants.iter_mut().filter_map(|v| v.payload.as_mut()) {
                        this.ty(ty)?;
                    }
                }
                Item::Impl {
                    capability,
                    target,
                    methods,
                    generics,
                } => {
                    this.generics.clone_from(generics);
                    this.ty(target)?;
                    if let Some(class) = capability {
                        this.class_ref(class)?;
                    }
                    for f in methods {
                        if matches!(target, Type::Named { path, args } if path == &["str"] && args.is_empty())
                        {
                            this.binding(&mut f.name);
                        }
                        this.function(f)?;
                    }
                }
                Item::Import { .. } => {}
            }
            this.generics.clear();
        }
        for item in &p.items {
            if let Item::Import {
                public: true,
                paths,
            } = item
            {
                for path in paths {
                    let imported =
                        &this.imports[path.segments.last().expect("nonempty import path")];
                    forward_symbols(&mut exports, &imported.functions)?;
                    forward_symbols(&mut public_types, &imported.types)?;
                    forward_symbols(&mut public_classes, &imported.classes)?;
                }
            }
        }
        p.items.retain(|item| !matches!(item, Item::Import { .. }));
        this.block(&mut p.body)?;
        Ok(Exports {
            functions: exports,
            types: public_types,
            classes: public_classes,
        })
    }

    fn class_ref(&mut self, class: &mut ClassRef) -> Result<(), Diagnostic> {
        self.source_span(&mut class.span);
        self.class_path(&mut class.path)
    }

    fn class_path(&self, path: &mut Vec<String>) -> Result<(), Diagnostic> {
        match path.as_slice() {
            [_] => self.binding_name(&mut path[0]),
            [module, name] => {
                let qualified = self
                    .imports
                    .get(module)
                    .and_then(|exports| exports.classes.get(name))
                    .ok_or_else(|| {
                        problem(format!("module `{module}` has no public class `{name}`"))
                    })?;
                *path = vec![qualified.clone()];
            }
            _ => return Err(problem("invalid class path")),
        }
        Ok(())
    }

    // Resolve the owner of an imported type or Type::member at its use site.
    fn import_type(&self, path: &mut Vec<String>) -> Result<bool, Diagnostic> {
        let [module, name, ..] = path.as_slice() else {
            return Ok(false);
        };
        let Some(exports) = self.imports.get(module) else {
            return Ok(false);
        };
        let ty = exports
            .types
            .get(name)
            .ok_or_else(|| problem(format!("module `{module}` has no public type `{name}`")))?;
        path.splice(..2, [ty.clone()]);
        Ok(true)
    }

    fn path(&self, path: &mut Vec<String>) -> Result<(), Diagnostic> {
        if path == &["str", "format"] {
            return Ok(());
        }
        if path.len() > 2 && self.import_type(path)? {
            return Ok(());
        }
        if let [module, member] = path.as_slice()
            && let Some(exports) = self.imports.get(module)
        {
            let symbol = exports.functions.get(member).ok_or_else(|| {
                problem(format!(
                    "module `{module}` has no public function `{member}`"
                ))
            })?;
            *path = vec![symbol.clone()];
        } else if (path.len() == 1 || path.first().is_some_and(|n| self.types.contains(n)))
            && let Some(name) = path.first_mut()
            && (name != "print" || self.functions.contains(name))
        {
            self.binding_name(name);
        }
        Ok(())
    }
    fn binding_name(&self, name: &mut String) {
        if !self.prefix.is_empty() {
            name.insert_str(0, &self.prefix);
        }
    }
}

impl Visit for Namespace {
    fn source_span(&mut self, span: &mut vita_parser::ast::Span) {
        span.start += self.offset;
        span.end += self.offset;
    }
    fn binding(&mut self, name: &mut String) {
        self.binding_name(name);
    }
    fn expr(&mut self, e: &mut Expr) -> Result<(), Diagnostic> {
        self.source_span(&mut e.span);
        // Class::binding.method() keeps the ordinary receiver/writeback path.
        if let ExprKind::Call { callee, .. } = &mut e.kind
            && let ExprKind::Field {
                receiver: Some(receiver),
                name,
            } = &mut callee.kind
            && let ExprKind::Name(path) = &mut receiver.kind
            && let Some((binding, prefix)) = path.split_last()
            && (matches!(prefix, [class] if self.classes.contains(class))
                || matches!(prefix, [module, class] if self.imports.get(module).is_some_and(|exports| exports.classes.contains_key(class))))
        {
            let mut class = prefix.to_vec();
            self.class_path(&mut class)?;
            *name = format!("{}::{name}", class.join("::"));
            let start = receiver.span.end - binding.len();
            *path = vec![binding.clone()];
            receiver.span.start = start;
        }
        if let ExprKind::Name(p) = &mut e.kind
            && p.as_slice() != ["#receiver"]
        {
            self.path(p)?;
        }
        visit::walk_expr(self, e)
    }
    fn pattern(&mut self, pat: &mut Pattern) -> Result<(), Diagnostic> {
        if let Pattern::Variant {
            path,
            payload,
            payload_span,
        } = pat
        {
            if let Some(span) = payload_span {
                self.source_span(span);
            }
            if !self.import_type(path)? && path.first().is_some_and(|n| self.types.contains(n)) {
                self.binding_name(&mut path[0]);
            }
            if let Some(n) = payload {
                self.binding_name(n);
            }
        }
        Ok(())
    }
    fn function(&mut self, function: &mut Function) -> Result<(), Diagnostic> {
        for (_, class) in &mut function.bounds {
            self.class_ref(class)?;
        }
        let outer = self.generics.len();
        self.generics.extend(function.generics.iter().cloned());
        let result = visit::walk_function(self, function);
        self.generics.truncate(outer);
        result
    }
    fn type_pattern(&mut self, ty: &mut Type) -> Result<(), Diagnostic> {
        if let Type::Named { path, args } = ty
            && args.is_empty()
            && matches!(path.as_slice(), [module, name]
                if self.imports.get(module).is_some_and(|exports| exports.classes.contains_key(name)))
        {
            return self.class_path(path);
        }
        self.ty(ty)
    }
    fn ty(&mut self, t: &mut Type) -> Result<(), Diagnostic> {
        if let Type::Named { path, .. } = t
            && let [module, member] = path.as_slice()
            && self
                .imports
                .get(module)
                .and_then(|exports| exports.functions.get(member))
                .is_some_and(|s| s == "#octets")
        {
            *path = vec!["#octets".to_owned()];
        }
        if let Type::Named { path, args } = t
            && !self.import_type(path)?
            && !matches!(path.as_slice(), [name] if args.is_empty() && self.generics.contains(name))
            && path.first().is_some_and(|n| self.types.contains(n))
        {
            self.binding_name(&mut path[0]);
        }
        visit::walk_type(self, t)
    }
}

struct Location {
    start: usize,
    line: usize,
    path: PathBuf,
}

struct LocatedDiagnostic {
    path: PathBuf,
    span: std::ops::Range<usize>,
    diagnostic: Diagnostic,
}

impl LocatedDiagnostic {
    fn at_start(path: &Path, diagnostic: Diagnostic) -> Self {
        Self {
            path: path.to_path_buf(),
            span: 0..0,
            diagnostic,
        }
    }

    fn for_compiler(mut self, root: &Path) -> Diagnostic {
        if self.path != root {
            self.diagnostic.path = Some(self.path);
        }
        self.diagnostic
    }
}

impl From<LocatedDiagnostic> for crate::EditorDiagnostic {
    fn from(error: LocatedDiagnostic) -> Self {
        Self {
            path: error.path,
            start: error.span.start,
            end: error.span.end,
            message: error.diagnostic.message,
        }
    }
}

fn parse(path: &Path, source: &str) -> Result<Program, LocatedDiagnostic> {
    vita_parser::parse(source).map_err(|error| {
        let before = &source[..error.span.start];
        let line = before.bytes().filter(|c| *c == b'\n').count() + 1;
        let column = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        LocatedDiagnostic {
            path: path.to_path_buf(),
            span: error.span.start..error.span.end,
            diagnostic: Diagnostic::new(
                Span {
                    line,
                    column,
                    source: 0,
                },
                error.message,
            ),
        }
    })
}

/// Resolve the identity of an unsaved file by canonicalizing its closest
/// existing ancestor. This also makes relative paths and symlink aliases agree.
fn file_identity(file: &Path) -> PathBuf {
    for ancestor in file.ancestors() {
        let directory = if ancestor.as_os_str().is_empty() {
            Path::new(".")
        } else {
            ancestor
        };
        if let Ok(path) = directory.canonicalize() {
            let rest = file
                .strip_prefix(ancestor)
                .expect("an ancestor is a prefix");
            return if rest.as_os_str().is_empty() {
                path
            } else {
                path.join(rest)
            };
        }
    }
    file.to_path_buf()
}

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
enum ModuleIdentity {
    File(PathBuf),
    Embedded {
        name: &'static str,
        source: &'static str,
    },
}

// Only files registered by the toolchain build can use private runtime imports.
const RUNTIME_SOURCES: &[(&str, &str, &str)] =
    &include!(concat!(env!("OUT_DIR"), "/runtime_sources.rs"));

fn runtime_path(file: &Path) -> Option<&'static Path> {
    RUNTIME_SOURCES
        .iter()
        .find(|(_, disk, _)| file == Path::new(disk))
        .map(|(name, _, _)| Path::new(name))
}

struct Loader<'a> {
    stdlib: Option<PathBuf>,
    checkout_planets: Option<BTreeMap<String, PathBuf>>,
    packages: super::package_imports::PackageImports,
    source: String,
    locations: Vec<Location>,
    next_line: usize,
    items: Vec<Item>,
    loaded: BTreeMap<ModuleIdentity, Exports>,
    // The index is the temporary namespace ID assigned immediately after
    // linking a file's dependencies.
    modules: Vec<ModuleIdentity>,
    resolved_imports: Vec<(PathBuf, Imports)>,
    editor_imports: Option<Vec<crate::EditorSymbol>>,
    visiting: BTreeSet<ModuleIdentity>,
    overlays: BTreeMap<PathBuf, (&'a Path, &'a str)>,
}

impl<'a> Loader<'a> {
    fn new(path: &Path, source: &str) -> Self {
        let stdlib = super::stdlib::root().map(|dir| file_identity(&dir));
        Self {
            source: source.to_owned(),
            locations: vec![Location {
                start: 0,
                line: 1,
                path: path.to_path_buf(),
            }],
            next_line: 2 + source.bytes().filter(|c| *c == b'\n').count(),
            items: Vec::new(),
            loaded: BTreeMap::new(),
            modules: Vec::new(),
            resolved_imports: Vec::new(),
            editor_imports: None,
            checkout_planets: super::stdlib::checkout_planets(stdlib.as_deref()),
            stdlib,
            packages: Default::default(),
            visiting: BTreeSet::new(),
            overlays: BTreeMap::new(),
        }
    }

    fn link(
        &mut self,
        program: &mut Program,
        path: &Path,
        origin: Option<&Path>,
        output: Option<&Path>,
        library: bool,
    ) -> Result<(), LocatedDiagnostic> {
        let origin = origin.map(file_identity);
        if let Some(file) = &origin {
            self.visiting.insert(ModuleIdentity::File(file.clone()));
        }
        let trusted = origin
            .as_deref()
            .is_some_and(|file| self.is_stdlib(file) || runtime_path(file).is_some());
        let imports = self.resolve(program, origin.as_deref(), path, 0, trusted)?;
        if let Some(target) = output.and_then(|p| p.canonicalize().ok())
            && self
                .loaded
                .contains_key(&ModuleIdentity::File(target.clone()))
        {
            return Err(LocatedDiagnostic::at_start(
                path,
                problem(format!(
                    "refusing to overwrite imported source {}",
                    target.display()
                )),
            ));
        }
        // A standalone library must give its declarations the same identities
        // they have when linked into a consuming project.
        let prefix = if library {
            let entry = origin.expect("a library entry has a file");
            let standard = self.standard_path(&entry);
            let prefix = self.module_prefix(standard.as_deref());
            self.modules.push(ModuleIdentity::File(entry));
            prefix
        } else {
            String::new()
        };
        Namespace::apply(program, prefix, imports, 0)
            .map_err(|error| LocatedDiagnostic::at_start(path, error))?;
        program.items.append(&mut self.items);
        Ok(())
    }

    fn read(
        &mut self,
        identity: ModuleIdentity,
        origin: &Path,
        depth: usize,
    ) -> Result<Exports, LocatedDiagnostic> {
        if let Some(exports) = self.loaded.get(&identity) {
            return Ok(exports.clone());
        }
        let from_importer = |message| LocatedDiagnostic::at_start(origin, problem(message));
        if depth > 128 {
            return Err(from_importer("import nesting exceeds 128 modules".into()));
        }
        let (path, file, bundled_source) = match &identity {
            ModuleIdentity::File(file) => (file.as_path(), Some(file.as_path()), None),
            ModuleIdentity::Embedded { name, source } => (Path::new(name), None, Some(*source)),
        };
        if !self.visiting.insert(identity.clone()) {
            return Err(from_importer(format!(
                "cyclic import of {}",
                path.display()
            )));
        }
        let disk_source;
        let (path, source) = if let Some(source) = bundled_source {
            (path, source)
        } else if let Some(&(path, source)) = self.overlays.get(path) {
            (path, source)
        } else {
            disk_source = std::fs::read_to_string(path)
                .map_err(|error| from_importer(format!("{}: {error}", path.display())))?;
            (path, disk_source.as_str())
        };
        let mut module = parse(path, source)?;
        if !module.body.statements.is_empty() || module.body.tail.is_some() {
            return Err(LocatedDiagnostic::at_start(
                path,
                problem("imported module has executable top-level code"),
            ));
        }
        let names = self.resolve(
            &mut module,
            file,
            path,
            depth,
            file.is_none_or(|file| self.is_stdlib(file) || runtime_path(file).is_some()),
        )?;
        self.source.push('\n');
        let offset = self.source.len();
        self.locations.push(Location {
            start: offset,
            line: self.next_line,
            path: path.to_path_buf(),
        });
        self.source.push_str(source);
        self.next_line += source.bytes().filter(|c| *c == b'\n').count() + 1;
        let standard = match file {
            Some(file) => self.standard_path(file),
            None => Some(path.to_path_buf()),
        };
        let prefix = self.module_prefix(standard.as_deref());
        let exports = Namespace::apply(&mut module, prefix, names, offset)
            .map_err(|error| LocatedDiagnostic::at_start(path, error))?;
        self.items.extend(module.items);
        self.visiting.remove(&identity);
        self.modules.push(identity.clone());
        self.loaded.insert(identity, exports.clone());
        Ok(exports)
    }

    fn module_prefix(&self, standard: Option<&Path>) -> String {
        let module = self.modules.len();
        // Only the toolchain's packed byte routines may transfer buffer ownership at a call.
        if standard == Some(Path::new("stdlib/bytes/src/buffer.vita")) {
            return format!("#m{module}.#packed.");
        }
        format!("#m{module}.")
    }

    fn is_stdlib(&self, file: &Path) -> bool {
        let Some(root) = self.stdlib.as_ref() else {
            return false;
        };
        if let Some(planets) = &self.checkout_planets {
            return planets
                .values()
                .any(|planet| file.starts_with(planet.join("src")));
        }
        let Ok(relative) = file.strip_prefix(root) else {
            return false;
        };
        if root.join("venus.toml").is_file() {
            return relative.starts_with("src");
        }
        let mut parts = relative.components();
        parts.next().is_some_and(|planet| {
            parts.as_path().starts_with("src")
                && super::stdlib::standard_planet(root, planet.as_os_str())
        })
    }

    // Planet ABI names must survive installation outside the source checkout.
    fn standard_path(&self, file: &Path) -> Option<PathBuf> {
        if let Some(name) = runtime_path(file) {
            return Some(name.to_owned());
        }
        let root = self.stdlib.as_ref()?;
        if let Some(planets) = &self.checkout_planets {
            return planets.iter().find_map(|(name, planet)| {
                let relative = file.strip_prefix(planet).ok()?;
                relative
                    .starts_with("src")
                    .then(|| Path::new("stdlib").join(name).join(relative))
            });
        }
        if !self.is_stdlib(file) || root.join("venus.toml").is_file() {
            return None;
        }
        Some(Path::new("stdlib").join(file.strip_prefix(root).ok()?))
    }

    fn file_key(&self, file: &Path) -> String {
        self.standard_path(file).map_or_else(
            || stable_path(file),
            |path| path.to_string_lossy().into_owned(),
        )
    }

    fn standard_module(
        &self,
        path: &[String],
        document: &Path,
        embedded_importer: bool,
    ) -> Option<ModuleIdentity> {
        let (first, rest) = path.split_first()?;
        let relative = if first == "stdlib"
            && let Some((planet, modules)) = rest.split_first()
        {
            if let Some(root) = &self.stdlib {
                if let Some(planets) = &self.checkout_planets {
                    planets
                        .get(planet)?
                        .join(super::stdlib::module_path("", modules))
                // Keep toolchains installed with the older single-planet layout usable.
                } else if root.join("venus.toml").is_file() {
                    Path::new("src")
                        .join(rest.iter().collect::<PathBuf>())
                        .with_extension("vita")
                } else {
                    if !super::stdlib::standard_planet(root, planet.as_ref()) {
                        return None;
                    }
                    super::stdlib::module_path(planet, modules)
                }
            } else {
                super::stdlib::module_path(planet, modules)
            }
        } else if embedded_importer {
            document
                .strip_prefix("stdlib")
                .ok()?
                .parent()?
                .join(path.iter().collect::<PathBuf>())
                .with_extension("vita")
        } else {
            return None;
        };

        if let Some(root) = &self.stdlib {
            let file = file_identity(&root.join(relative));
            return (file.exists() || self.overlays.contains_key(&file))
                .then_some(ModuleIdentity::File(file));
        }
        let (name, source) = super::stdlib::embedded(&Path::new("stdlib").join(relative))?;
        Some(ModuleIdentity::Embedded { name, source })
    }

    fn resolve(
        &mut self,
        p: &mut Program,
        origin: Option<&Path>,
        document: &Path,
        depth: usize,
        bundled: bool,
    ) -> Result<Imports, LocatedDiagnostic> {
        let runtime_origin = match origin {
            Some(file) => runtime_path(file),
            None if bundled => Some(document),
            None => None,
        };
        let mut map = Imports::new();
        let track = depth == 0 && self.editor_imports.is_some();
        for import in imports(p) {
            let path = import.segments;
            let mut target = None;
            let exports = if path == ["runtime", "time_abi"]
                && runtime_origin == Some(Path::new("runtime/host/src/time.vita"))
            {
                time_abi_intrinsics()
            } else if path == ["runtime", "bytes_abi"]
                && runtime_origin == Some(Path::new("runtime/core/src/bytes.vita"))
            {
                Exports::from(BTreeMap::from([(
                    "normalize".into(),
                    super::NORMALIZE_HEX.into(),
                )]))
            } else if path == ["runtime", "thread_abi"]
                && runtime_origin == Some(Path::new("runtime/concurrency/src/thread.vita"))
            {
                Exports::from(BTreeMap::from([(
                    "online_processors".into(),
                    super::THREAD_COUNT.into(),
                )]))
            } else if path == ["runtime", "sync_abi"]
                && runtime_origin == Some(Path::new("runtime/concurrency/src/sync.vita"))
            {
                Exports::from(BTreeMap::from([(
                    "dispatch".into(),
                    super::SYNC_DISPATCH.into(),
                )]))
            } else if path.first().is_some_and(|name| name == "runtime") {
                let entry = match path.as_slice() {
                    [_, planet, module] if bundled => {
                        let key = format!("runtime/{planet}/src/{module}.vita");
                        RUNTIME_SOURCES.iter().find(|(name, _, _)| *name == key)
                    }
                    _ => None,
                };
                let Some(&(name, disk, source)) = entry else {
                    return Err(LocatedDiagnostic::at_start(
                        document,
                        problem(format!(
                            "unknown or private runtime module `{}`",
                            path.join("::")
                        )),
                    ));
                };
                let module = if (self.checkout_planets.is_some()
                    || origin.and_then(runtime_path).is_some())
                    && Path::new(disk).is_file()
                {
                    ModuleIdentity::File(PathBuf::from(disk))
                } else {
                    ModuleIdentity::Embedded { name, source }
                };
                if track {
                    target = Some(module.clone());
                }
                self.read(module, document, depth + 1)?
            } else if let Some(b) = builtin(&path, bundled) {
                b
            } else {
                let name = path.join("::");
                let declared = if let Some(origin) =
                    origin.filter(|_| !bundled || self.checkout_planets.is_some())
                {
                    self.packages
                        .dependency(origin, &name)
                        .map_err(|error| LocatedDiagnostic::at_start(document, error))?
                } else {
                    None
                };
                let standard = self.standard_module(&path, document, bundled && origin.is_none());
                let local = origin.map(|file| {
                    file.parent()
                        .unwrap_or(Path::new("."))
                        .join(path.iter().collect::<PathBuf>())
                        .with_extension("vita")
                });
                let module = if let Some(entry) = declared {
                    if local.as_ref().is_some_and(|file| {
                        file.exists() || self.overlays.contains_key(&file_identity(file))
                    }) {
                        return Err(LocatedDiagnostic::at_start(
                            document,
                            problem(format!(
                                "import `{name}` names both a local module and a Venus dependency"
                            )),
                        ));
                    }
                    ModuleIdentity::File(file_identity(&entry))
                } else if let Some(module) = &standard {
                    module.clone()
                } else if let Some(local) = local {
                    ModuleIdentity::File(file_identity(&local))
                } else {
                    return Err(LocatedDiagnostic::at_start(
                        document,
                        problem(format!("import `{name}` requires a module file")),
                    ));
                };
                if !bundled
                    && let ModuleIdentity::File(file) = &module
                    && runtime_path(file).is_some()
                {
                    return Err(LocatedDiagnostic::at_start(
                        document,
                        problem(format!("unknown or private runtime module `{name}`")),
                    ));
                }
                let toolchain_module = standard.as_ref() == Some(&module);
                if track {
                    target = Some(module.clone());
                }
                let mut exports = self.read(module, document, depth + 1)?;
                if toolchain_module && path == ["stdlib", "ffi"] {
                    exports.functions.extend(ffi_intrinsics());
                }
                if toolchain_module && path == ["stdlib", "thread"] {
                    exports
                        .functions
                        .insert("parallel".into(), "stdlib::thread::parallel".into());
                }
                exports
            };
            if track
                && let Some(symbol) = navigation::import_symbol(
                    &path,
                    import.name_span,
                    &exports,
                    target.as_ref(),
                    self,
                )
            {
                self.editor_imports.as_mut().unwrap().push(symbol);
            }
            bind_import(&mut map, &path, exports)
                .map_err(|error| LocatedDiagnostic::at_start(document, error))?;
        }
        if !map.is_empty() {
            self.resolved_imports
                .push((document.to_owned(), map.clone()));
        }
        Ok(map)
    }

    fn locate(&self, mut diagnostic: Diagnostic) -> LocatedDiagnostic {
        let index = self
            .locations
            .partition_point(|location| location.line <= diagnostic.span.line)
            - 1;
        let location = &self.locations[index];
        let end = self
            .locations
            .get(index + 1)
            .map_or(self.source.len(), |next| next.start - 1);
        let source = &self.source[location.start..end];
        diagnostic.span.line -= location.line - 1;
        let span = diagnostic_range(source, diagnostic.span);
        LocatedDiagnostic {
            path: location.path.clone(),
            span,
            diagnostic,
        }
    }

    fn remap_checked_spans(&self, program: &mut crate::Program) {
        program.source_files = self
            .locations
            .iter()
            .map(|location| location.path.clone())
            .collect();
        // Preserve the defining file when converting a combined line number.
        let remap = |span: &mut Span| {
            let index = self
                .locations
                .partition_point(|location| location.line <= span.line);
            if let Some(location) = index.checked_sub(1).and_then(|i| self.locations.get(i)) {
                span.line -= location.line - 1;
                if location.path != Path::new("<memory>") {
                    span.source = index;
                }
            }
        };
        for function in &mut program.functions {
            super::spans::remap_block(&mut function.body, &remap);
        }
    }
}

fn diagnostic_range(source: &str, span: Span) -> std::ops::Range<usize> {
    let mut offset = 0;
    for (index, line) in source.split('\n').enumerate() {
        if index + 1 == span.line {
            let start = line.floor_char_boundary(span.column.saturating_sub(1).min(line.len()));
            let token = &line[start..];
            let width = if token.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic()) {
                token
                    .bytes()
                    .take_while(|b| *b == b'_' || b.is_ascii_alphanumeric())
                    .count()
            } else {
                token.chars().next().map_or(0, char::len_utf8)
            };
            let end = start + width;
            return offset + start..offset + end;
        }
        offset += line.len() + 1;
    }
    source.len()..source.len()
}

pub(crate) fn compile_path(
    path: &Path,
    src: &str,
    output: Option<&Path>,
    library: bool,
) -> Result<crate::Program, Diagnostic> {
    compile_path_with_imports(path, src, output, library, Default::default())
}

pub(crate) fn compile_path_with_imports(
    path: &Path,
    src: &str,
    output: Option<&Path>,
    library: bool,
    imports: PackageImports,
) -> Result<crate::Program, Diagnostic> {
    compile(Some(path), src, output, library, imports)
}

pub(crate) struct PreparedPath {
    path: PathBuf,
    root: PathBuf,
    library: bool,
    program: Program,
    loader: Loader<'static>,
    root_owner: String,
    module_owners: Vec<String>,
}

pub(crate) struct BuildProvenance {
    pub(crate) owners: Vec<String>,
    pub(crate) function_keys: Vec<String>,
}

#[cfg(test)]
pub(crate) fn prepare_path(
    path: &Path,
    src: &str,
    output: Option<&Path>,
    library: bool,
) -> Result<PreparedPath, Diagnostic> {
    prepare_path_with_imports(path, src, output, library, Default::default())
}

pub(crate) fn prepare_path_with_imports(
    path: &Path,
    src: &str,
    output: Option<&Path>,
    library: bool,
    imports: PackageImports,
) -> Result<PreparedPath, Diagnostic> {
    let (program, loader) = prepare(path, Some(path), src, output, library, imports)?;
    let root = file_identity(path);
    let fallback = root.parent().unwrap_or(&root);
    let file_owner = |file: &Path| {
        loader.standard_path(file).map_or_else(
            || owner(file, fallback),
            |path| {
                path.components()
                    .take(2)
                    .collect::<PathBuf>()
                    .to_string_lossy()
                    .into_owned()
            },
        )
    };
    let root_owner = file_owner(&root);
    let module_owners = loader
        .modules
        .iter()
        .map(|module| match module {
            ModuleIdentity::File(file) => file_owner(file),
            ModuleIdentity::Embedded { name, .. } => {
                name.split('/').take(2).collect::<Vec<_>>().join("/")
            }
        })
        .collect();
    Ok(PreparedPath {
        path: path.to_path_buf(),
        root,
        library,
        program,
        loader,
        root_owner,
        module_owners,
    })
}

fn owner(file: &Path, fallback: &Path) -> String {
    let root = super::package_imports::project_root(file).unwrap_or(fallback);
    root.to_str()
        .map_or_else(|| format!("{root:?}"), str::to_owned)
}

impl PreparedPath {
    /// Linked source bytes, file boundaries and canonical resolution must agree
    /// before a build may reuse previously checked code.
    pub(crate) fn fingerprint(&self) -> Vec<u8> {
        let locations: Vec<_> = self
            .loader
            .locations
            .iter()
            .map(|location| (location.start, location.line, &location.path))
            .collect();
        format!(
            "{:?}",
            (
                &self.root,
                self.library,
                &self.root_owner,
                &self.module_owners,
                &locations,
                &self.loader.resolved_imports,
                &self.loader.source,
            )
        )
        .into_bytes()
    }

    pub(crate) fn lower(self) -> Result<(crate::Program, BuildProvenance), Diagnostic> {
        let mut keys = Vec::new();
        let mut program =
            crate::redesign::lower_with_keys(self.program, &self.loader.source, &mut keys)
                .map_err(|error| self.loader.locate(error).for_compiler(&self.path))?;
        self.loader.remap_checked_spans(&mut program);
        let owners = program
            .functions
            .iter()
            .map(|function| {
                super::module_of(&function.name)
                    .map_or(&self.root_owner, |module| &self.module_owners[module])
                    .clone()
            })
            .collect();
        let root = self.loader.file_key(&self.root);
        let modules: Vec<_> = self
            .loader
            .modules
            .iter()
            .map(|identity| match identity {
                ModuleIdentity::File(file) => self.loader.file_key(file),
                ModuleIdentity::Embedded { name, .. } => (*name).to_owned(),
            })
            .collect();
        let function_keys = program
            .functions
            .iter()
            .zip(keys)
            .map(|(function, key)| {
                let file =
                    super::module_of(&function.name).map_or(&root, |module| &modules[module]);
                format!("{file}|{}", stable_key(&key, &modules))
            })
            .collect();
        Ok((
            program,
            BuildProvenance {
                owners,
                function_keys,
            },
        ))
    }
}

fn stable_path(path: &Path) -> String {
    use std::fmt::Write;
    let mut key = String::new();
    for byte in path.as_os_str().as_encoded_bytes() {
        write!(key, "{byte:02x}").expect("writing to a string");
    }
    key
}

fn stable_key(key: &str, modules: &[String]) -> String {
    let mut stable = String::new();
    let mut rest = key;
    while let Some((before, after)) = rest.split_once("#m") {
        stable.push_str(before);
        if let Some((id, suffix)) = after.split_once('.')
            && let Ok(id) = id.parse::<usize>()
            && let Some(module) = modules.get(id)
        {
            stable.push_str("#module:");
            stable.push_str(module);
            stable.push('.');
            rest = suffix;
        } else {
            stable.push_str("#m");
            rest = after;
        }
    }
    stable.push_str(rest);
    stable
}

pub(crate) fn compile_inline(source: &str) -> Result<crate::Program, Diagnostic> {
    compile(None, source, None, false, Default::default())
}

fn compile(
    origin: Option<&Path>,
    src: &str,
    output: Option<&Path>,
    library: bool,
    imports: PackageImports,
) -> Result<crate::Program, Diagnostic> {
    let path = origin.unwrap_or(Path::new("<memory>"));
    let (program, loader) = prepare(path, origin, src, output, library, imports)?;
    let mut program = crate::redesign::lower(program, &loader.source)
        .map_err(|error| loader.locate(error).for_compiler(path))?;
    loader.remap_checked_spans(&mut program);
    Ok(program)
}

fn prepare(
    path: &Path,
    origin: Option<&Path>,
    src: &str,
    output: Option<&Path>,
    library: bool,
    imports: PackageImports,
) -> Result<(Program, Loader<'static>), Diagnostic> {
    let mut program = parse(path, src).map_err(|error| error.for_compiler(path))?;
    if library && !is_library(&program) {
        return Err(problem(
            "a library entry must contain declarations only and have no main function",
        ));
    }
    let mut loader = Loader::new(path, src);
    loader.packages = imports;
    loader
        .link(&mut program, path, origin, output, library)
        .map_err(|error| error.for_compiler(path))?;
    if library {
        add_check_entry(&mut program);
    }
    Ok((program, loader))
}

pub(crate) fn analyze(
    path: &Path,
    source: &str,
    overlays: &HashMap<PathBuf, String>,
    hovers: &mut Vec<crate::redesign::HoverInfo>,
    symbols: &mut Vec<crate::EditorSymbol>,
) -> Result<(), crate::EditorDiagnostic> {
    if let Some(module) = crate::llvm::bootstrap::modules::for_path(path) {
        if let Ok(mut program) = vita_parser::parse(source) {
            let files = [Location {
                start: 0,
                line: 1,
                path: path.to_owned(),
            }];
            let mut index = navigation::Index::new(source, source.len(), &files, symbols);
            index.abi(module, path);
            index.collect(&mut program)?;
        }
        // Bootstrap diagnostics and local types come from the same by-value checker as native codegen.
        let starts: Vec<_> = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let hovers = std::cell::RefCell::new(hovers);
        return module
            .check(source, &|name, span, ty| {
                if let Some(line) = starts.get(span.line.saturating_sub(1)) {
                    let start = line + span.column.saturating_sub(1);
                    let end = start + name.len();
                    if source.get(start..end) == Some(name) {
                        hovers.borrow_mut().push(crate::redesign::HoverInfo {
                            start,
                            end,
                            ty: ty.to_string(),
                        });
                    }
                }
            })
            .map(|_| ())
            .map_err(|diagnostic| {
                LocatedDiagnostic {
                    path: path.to_owned(),
                    span: diagnostic_range(source, diagnostic.span),
                    diagnostic,
                }
                .into()
            });
    }
    let mut program = parse(path, source)?;
    let mut loader = Loader::new(path, source);
    let file = file_identity(path);
    if !loader.is_stdlib(&file)
        && let Some((root, members)) = super::stdlib::editor_checkout(&file)
    {
        loader.stdlib = Some(root);
        loader.checkout_planets = Some(members);
    }
    loader.overlays = overlays
        .iter()
        .map(|(path, source)| (file_identity(path), (path.as_path(), source.as_str())))
        .collect();
    loader.editor_imports = Some(Vec::new());
    let linked = loader.link(&mut program, path, Some(path), None, false);
    symbols.extend(loader.editor_imports.take().unwrap());
    linked?;
    let mut index =
        navigation::Index::new(&loader.source, source.len(), &loader.locations, symbols);
    index.intrinsics(&loader, &program);
    index.collect(&mut program)?;
    if is_library(&program) {
        add_check_entry(&mut program);
    }
    let mut calls = Vec::new();
    let result = crate::redesign::lower_with_hovers(program, &loader.source, hovers, &mut calls);
    index.resolved_calls(calls);
    result
        .map(|_| ())
        .map_err(|error| loader.locate(error).into())
}

fn is_library(program: &Program) -> bool {
    program.body.statements.is_empty()
        && program.body.tail.is_none()
        && !program
            .items
            .iter()
            .any(|item| matches!(item, Item::Function(f) if f.name == "main"))
}

fn add_check_entry(program: &mut Program) {
    program.items.push(Item::Function(Function {
        source: None,
        bounds: vec![],
        public: false,
        name: "main".into(),
        generics: vec![],
        params: vec![],
        return_type: None,
        body: Block {
            statements: vec![],
            tail: None,
        },
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "vita-module-provenance-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }

        fn planet(&self, name: &str) -> PathBuf {
            let dir = self.0.join(name);
            fs::create_dir(&dir).unwrap();
            fs::write(
                dir.join("venus.toml"),
                "[project]\nname = \"same\"\n[lib]\n",
            )
            .unwrap();
            dir
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn standalone_binary_loads_separate_standard_library_planets() {
        let path = Path::new("demo.vita");
        let source = r#"#stdlib::{path, math, time}; print(path::basename("/a/b")); print(math::gcd(12, 8)); print(time::utc(0) => { Result::Ok(value) => value, Result::Err(_) => "" });"#;
        let mut program = parse(path, source)
            .map_err(|e| e.for_compiler(path))
            .unwrap();
        let mut loader = Loader::new(path, source);
        loader.stdlib = None;
        loader.checkout_planets = None;
        loader
            .link(&mut program, path, None, None, false)
            .map_err(|e| e.for_compiler(path))
            .unwrap();
        crate::redesign::lower_with_keys(program, &loader.source, &mut Vec::new()).unwrap();
    }

    #[test]
    fn result_shorthand_uses_the_defining_modules_result() {
        let scratch = Scratch::new();
        let dir = scratch.planet("constructors");
        fs::write(
            dir.join("local.vita"),
            r#"
            @enum Result { Ok(i32), Err(str) }
            @fn read() -> Result { Ok(7) }
            @fn use_local(r: Result) { r => { Ok(n) => n, Err(_) => 0 } }
        "#,
        )
        .unwrap();
        fs::write(
            dir.join("builtin.vita"),
            r#"
            @fn read() -> Result<i32, str> { Err("bad") }
        "#,
        )
        .unwrap();
        let program = compile_path(
            &dir.join("main.vita"),
            r#"
            #local; #builtin;
            print(local::use_local(local::read()));
            builtin::read() => { Ok(_) => print("ok"), Result::Err(e) => print(e) };
        "#,
            None,
            false,
        )
        .unwrap();
        assert_eq!(crate::interpreter::execute(&program, 1000).1, "7\nbad\n");
    }

    #[test]
    fn public_imports_forward_definitions_and_reject_name_collisions() {
        let scratch = Scratch::new();
        let dir = scratch.planet("exports");
        let entry = dir.join("main.vita");
        fs::write(
            dir.join("first.vita"),
            "@fn value() { 3 } fn hidden() { 4 }",
        )
        .unwrap();
        fs::write(dir.join("second.vita"), "@fn value() { 5 }").unwrap();
        let facade = dir.join("facade.vita");
        fs::write(&facade, "@#first;").unwrap();
        compile_path(&entry, "#facade; facade::value()", None, false).unwrap();
        assert!(compile_path(&entry, "#facade; facade::hidden()", None, false).is_err());
        fs::write(&facade, "@#first; @#second;").unwrap();
        let error = compile_path(&entry, "#facade; facade::value()", None, false).unwrap_err();
        assert!(error.to_string().contains("conflicting public export"));
    }

    #[test]
    fn a_dependency_alias_cannot_expose_a_private_runtime_module() {
        let scratch = Scratch::new();
        let app = scratch.planet("app");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/host/src/time.vita");
        let imports = PackageImports::from_argument(&format!(
            "{}\tclock\t{}\n",
            app.display(),
            path.display()
        ))
        .unwrap();
        let err = prepare_path_with_imports(
            &app.join("main.vita"),
            "#clock; clock::now_ns()",
            None,
            false,
            imports,
        )
        .err()
        .unwrap();
        assert!(err.to_string().contains("private runtime module"));
    }

    #[test]
    fn qualified_dependency_uses_its_manifest_entry_and_detects_local_conflicts() {
        let scratch = Scratch::new();
        let app = scratch.planet("app");
        let dependency = scratch.planet("codec");
        let source = dependency.join("custom.vita");
        fs::write(&source, "@fn value() -> i32 { 7 }").unwrap();
        fs::write(
            app.join("venus.toml"),
            "[dependencies]\ncodec = \"../codec\"\n",
        )
        .unwrap();
        fs::write(
            dependency.join("venus.toml"),
            "[project]\nname = \"bytes\"\nnamespace = \"image\"\n[lib]\nentry = \"custom.vita\"\n",
        )
        .unwrap();
        let main = app.join("main.vita");
        let source = "#codec; #image::bytes; codec::value() + bytes::value()";
        let prepared = prepare_path(&main, source, None, false).unwrap();
        let (program, _) = prepared.lower().unwrap();
        assert_eq!(
            crate::interpreter::run(&program, 1000).unwrap().to_string(),
            "14"
        );

        fs::create_dir(app.join("image")).unwrap();
        fs::write(app.join("image/bytes.vita"), "").unwrap();
        let diagnostic = prepare_path(&main, source, None, false).err().unwrap();
        assert!(
            diagnostic
                .to_string()
                .contains("names both a local module and a Venus dependency")
        );
    }

    #[test]
    fn declared_namespaced_member_takes_precedence_over_bundled_library() {
        let scratch = Scratch::new();
        let app = scratch.planet("app");
        let entry = scratch.planet("my-math").join("lib.vita");
        fs::write(&entry, "@fn answer() -> i32 { 42 }").unwrap();
        fs::write(
            app.join("venus.toml"),
            "[dependencies]\nmath = \"../my-math\"\n",
        )
        .unwrap();
        fs::write(
            entry.with_file_name("venus.toml"),
            "[project]\nname = \"math\"\nnamespace = \"stdlib\"\n[lib]\n",
        )
        .unwrap();
        let (program, _) = prepare_path(
            &app.join("main.vita"),
            "#stdlib::math; math::answer()",
            None,
            false,
        )
        .unwrap()
        .lower()
        .unwrap();
        assert_eq!(
            crate::interpreter::run(&program, 1000).unwrap().to_string(),
            "42"
        );
    }

    #[test]
    fn variadic_mappers_keep_their_planet_and_specialization_identity() {
        let scratch = Scratch::new();
        let app = scratch.planet("app");
        let lib = scratch.planet("lib");
        let other = scratch.planet("other");
        fs::write(
            lib.join("lib.vita"),
            "@fn render(xs: str... => { Literal(m) => str::format(\"{}\",m) }) { xs.len() }",
        )
        .unwrap();
        fs::write(other.join("lib.vita"), "@fn num() { 3 }").unwrap();
        fs::write(
            app.join("venus.toml"),
            "[dependencies]\nlib = \"../lib\"\nother = \"../other\"\n",
        )
        .unwrap();
        let main = app.join("main.vita");
        let keys = |imports: &str| {
            let source = format!(
                "{imports} fn early(flag: bool) -> usize {{
                    ? flag {{ lib::render(1, {{ return 2; }}); }}
                    lib::render(1, {{ return 3; }});
                }} print(early(true)); print(early(false)); print(lib::render(1));
                print(lib::render(1, other::num())); print(lib::render(true, 'a'));"
            );
            let (program, provenance) = prepare_path(&main, &source, None, false)
                .unwrap()
                .lower()
                .unwrap();
            let pairs: BTreeSet<_> = provenance
                .owners
                .into_iter()
                .zip(provenance.function_keys)
                .collect();
            assert_eq!(program.functions.len(), pairs.len());
            assert!(
                pairs
                    .iter()
                    .filter(|(owner, _)| owner == lib.to_str().unwrap())
                    .count()
                    >= 6
            );
            pairs
        };
        assert_eq!(keys("#lib; #other;"), keys("#other; #lib;"));
    }

    #[test]
    fn mapped_worker_links_once_for_local_and_imported_calls() {
        let scratch = Scratch::new();
        let app = scratch.planet("app");
        let tasks = scratch.planet("tasks");
        fs::write(
            tasks.join("lib.vita"),
            r#"
            #stdlib::thread;
            @fn work(xs: i64... => { i64(n) => n + 1i64 }) { xs[0] }
            @fn local() { thread::parallel(work, 1, 2)[0] }
        "#,
        )
        .unwrap();
        fs::write(
            app.join("venus.toml"),
            "[dependencies]\ntasks = \"../tasks\"\n",
        )
        .unwrap();
        let source = "#tasks; #stdlib::thread; print(tasks::local()); print(thread::parallel(tasks::work, 3, 4)[0]);";
        let (program, provenance) = prepare_path(&app.join("main.vita"), source, None, false)
            .unwrap()
            .lower()
            .unwrap();
        let workers: Vec<_> = program
            .functions
            .iter()
            .enumerate()
            .filter(|(_, function)| function.name.ends_with("#parallel"))
            .collect();
        assert_eq!(workers.len(), 1);
        assert_eq!(provenance.owners[workers[0].0], tasks.to_str().unwrap());
        let (result, output) = crate::interpreter::execute(&program, 10_000);
        result.unwrap();
        assert_eq!(output, "2\n4\n");
    }

    #[test]
    fn stable_specialized_keys_survive_import_reordering() {
        let scratch = Scratch::new();
        let app = scratch.planet("app");
        let a = scratch.planet("a");
        let b = scratch.planet("b");
        let main = app.join("main.vita");
        fs::write(
            a.join("lib.vita"),
            "@fn item<T>(n: T) { $next = || n; next() }",
        )
        .unwrap();
        fs::write(
            b.join("lib.vita"),
            "@fn item(n: i32) { n + 1 } struct Box { value: i32 } @fn read(boxed: Box) { boxed.value }",
        )
        .unwrap();
        fs::write(
            app.join("venus.toml"),
            "[dependencies]\na = \"../a\"\nb = \"../b\"\n",
        )
        .unwrap();
        let first = "#a; #b; print(a::item(1)); print(a::item(true)); b::item(2)";
        let second = "#b; #a; print(a::item(1)); print(a::item(true)); b::item(2)";
        let prepared = prepare_path(&main, first, None, false).unwrap();
        let fingerprint = prepared.fingerprint();
        assert_eq!(
            fingerprint,
            prepare_path(&main, first, None, false)
                .unwrap()
                .fingerprint()
        );
        let (program, provenance) = prepared.lower().unwrap();
        assert_eq!(program.functions.len(), provenance.owners.len());
        assert_eq!(program.functions.len(), provenance.function_keys.len());
        assert_eq!(provenance.owners[program.entry], app.to_str().unwrap());
        assert_eq!(
            provenance
                .owners
                .iter()
                .filter(|owner| *owner == a.to_str().unwrap())
                .count(),
            4,
        );
        assert_eq!(
            provenance
                .owners
                .iter()
                .filter(|owner| *owner == b.to_str().unwrap())
                .count(),
            2,
        );

        let reordered = prepare_path(&main, second, None, false).unwrap();
        assert_ne!(fingerprint, reordered.fingerprint());
        let (_, second_provenance) = reordered.lower().unwrap();
        let pairs = |provenance: BuildProvenance| -> BTreeSet<_> {
            provenance
                .owners
                .into_iter()
                .zip(provenance.function_keys)
                .collect()
        };
        let first_pairs = pairs(provenance);
        assert_eq!(first_pairs.len(), program.functions.len());
        assert_eq!(first_pairs, pairs(second_provenance));

        let standalone_source = fs::read_to_string(b.join("lib.vita")).unwrap();
        let (_, standalone) = prepare_path(&b.join("lib.vita"), &standalone_source, None, true)
            .unwrap()
            .lower()
            .unwrap();
        let standalone_pairs = pairs(standalone);
        assert_eq!(
            standalone_pairs.intersection(&first_pairs).count(),
            2,
            "the standalone library and its consumer should agree on the library symbol",
        );
    }

    #[test]
    fn fingerprint_captures_alias_rebinding_between_already_loaded_files() {
        let scratch = Scratch::new();
        let app = scratch.planet("app");
        let main = app.join("main.vita");
        let one = app.join("one.vita");
        let two = app.join("two.vita");
        fs::write(&one, "@fn item() { 1 }").unwrap();
        fs::write(&two, "@fn item() { 2 }").unwrap();
        let source = "#first; #second; #selected; selected::item()";
        let prepare = |selected: &Path| {
            let imports = PackageImports::from_argument(&format!(
                "{0}\tfirst\t{1}\n{0}\tsecond\t{2}\n{0}\tselected\t{3}\n",
                app.display(),
                one.display(),
                two.display(),
                selected.display()
            ))
            .unwrap();
            prepare_path_with_imports(&main, source, None, false, imports).unwrap()
        };
        let first = prepare(&one);
        let second = prepare(&two);
        assert_eq!(first.loader.source, second.loader.source);
        assert_ne!(first.fingerprint(), second.fingerprint());
        let run = |prepared: PreparedPath| {
            let (program, _) = prepared.lower().unwrap();
            crate::interpreter::execute(&program, 100_000).0.unwrap()
        };
        assert_eq!(run(first), crate::interpreter::Value::Integer(1));
        assert_eq!(run(second), crate::interpreter::Value::Integer(2));
    }

    #[test]
    fn imported_guard_uses_defining_file_coordinates() {
        use crate::diagnostic::FailureKind;
        use crate::interpreter::{self, RuntimeError};
        use std::process::Command;

        let scratch = Scratch::new();
        let main = scratch.0.join("main.vita");
        fs::write(
            scratch.0.join("leaf.vita"),
            "@fn quotient(x: i32) {\n  1 / x\n}",
        )
        .unwrap();
        let source = "#leaf;\n\n\n leaf::quotient(0)";
        let program = compile_path(&main, source, None, false).unwrap();
        let (cached, _) = prepare_path(&main, source, None, false)
            .unwrap()
            .lower()
            .unwrap();
        let check = |program| {
            let (result, _) = interpreter::execute(program, 100_000);
            let Err(RuntimeError::Failure { kind, span }) = result else {
                panic!("expected a checked failure, got {result:?}");
            };
            assert_eq!(kind, FailureKind::DivisionByZero);
            assert_eq!(span.line, 2);
            kind.diagnostic_at(span, program.source_file(span))
        };
        let expected = check(&program);
        assert_eq!(check(&cached), expected);

        let llvm = scratch.0.join("guard.ll");
        let bin = scratch.0.join("guard");
        fs::write(&llvm, crate::llvm::emit(&program)).unwrap();
        assert!(
            Command::new("opt")
                .args(["-passes=verify", "-disable-output"])
                .arg(&llvm)
                .status()
                .unwrap()
                .success()
        );
        for level in ["-O0", "-O2"] {
            let build = Command::new("clang")
                .arg(level)
                .arg(&llvm)
                .arg("-o")
                .arg(&bin)
                .output()
                .unwrap();
            assert!(build.status.success(), "{build:?}");
            let run = Command::new(&bin).output().unwrap();
            assert_eq!(run.status.code(), Some(70));
            assert_eq!(run.stderr, expected.as_bytes());
        }
    }
}
