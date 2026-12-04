use super::visit::{self, Visit};
use super::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;

#[derive(Clone)]
struct Exports(BTreeMap<String, String>);
type Imports = BTreeMap<String, Exports>;

fn builtin(path: &[String]) -> Option<Exports> {
    (path == ["stdlib", "io"]).then(|| {
        Exports(BTreeMap::from([
            ("print".into(), "print".into()),
            ("write".into(), super::WRITE.into()),
            ("writeln".into(), super::WRITELN.into()),
            ("read".into(), super::READ.into()),
            ("readln".into(), super::READLN.into()),
        ]))
    })
}

fn imports(p: &mut Program) -> Vec<Vec<String>> {
    let mut paths = Vec::new();
    p.items.retain(|i| match i {
        Item::Import { paths: p } => {
            paths.extend_from_slice(p);
            false
        }
        _ => true,
    });
    paths
}

fn bind_import(map: &mut Imports, path: &[String], exports: Exports) -> Result<(), Diagnostic> {
    let name = path.last().ok_or_else(|| problem("empty import path"))?;
    if map.insert(name.clone(), exports).is_some() {
        return Err(problem(format!("duplicate import name `{name}`")));
    }
    Ok(())
}

pub(super) fn resolve_inline(program: &mut Program) -> Result<(), Diagnostic> {
    let paths = imports(program);
    if paths.is_empty() {
        return Ok(());
    }
    let mut names = Imports::new();
    for path in paths {
        let exports = builtin(&path).ok_or_else(|| {
            problem(format!(
                "import `{}` requires a module file",
                path.join("::")
            ))
        })?;
        bind_import(&mut names, &path, exports)?;
    }
    Namespace::apply(program, "".into(), names, 0)?;
    Ok(())
}

struct Namespace {
    prefix: String,
    imports: Imports,
    types: BTreeSet<String>,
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
            generics: Vec::new(),
            functions: BTreeSet::new(),
            offset,
        };
        for item in &p.items {
            let name = match item {
                Item::Struct { name, .. } | Item::Enum { name, .. } => {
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
                Item::Struct {
                    name,
                    fields,
                    generics,
                } => {
                    this.generics.clone_from(generics);
                    this.binding(name);
                    for field in fields {
                        if let Some(ty) = &mut field.ty {
                            this.ty(ty)?;
                        }
                    }
                }
                Item::Enum {
                    name,
                    variants,
                    generics,
                } => {
                    this.generics.clone_from(generics);
                    this.binding(name);
                    for ty in variants.iter_mut().filter_map(|v| v.payload.as_mut()) {
                        this.ty(ty)?;
                    }
                }
                Item::Impl {
                    target,
                    methods,
                    generics,
                } => {
                    this.generics.clone_from(generics);
                    this.ty(target)?;
                    for f in methods {
                        this.function(f)?;
                    }
                }
                Item::Import { .. } => unreachable!("imports removed before linking"),
            }
            this.generics.clear();
        }
        this.block(&mut p.body)?;
        Ok(Exports(exports))
    }

    fn path(&self, path: &mut Vec<String>) -> Result<(), Diagnostic> {
        if let [module, member] = path.as_slice()
            && let Some(exports) = self.imports.get(module)
        {
            let symbol = exports.0.get(member).ok_or_else(|| {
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
        if let ExprKind::Name(p) = &mut e.kind {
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
            if path.first().is_some_and(|n| self.types.contains(n)) {
                self.binding_name(&mut path[0]);
            }
            if let Some(n) = payload {
                self.binding_name(n);
            }
        }
        Ok(())
    }
    fn function(&mut self, function: &mut Function) -> Result<(), Diagnostic> {
        let outer = self.generics.len();
        self.generics.extend(function.generics.iter().cloned());
        let result = visit::walk_function(self, function);
        self.generics.truncate(outer);
        result
    }
    fn ty(&mut self, t: &mut Type) -> Result<(), Diagnostic> {
        if let Type::Named { path, args } = t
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
            self.diagnostic.message =
                format!("{}: {}", self.path.display(), self.diagnostic.message);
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
            diagnostic: Diagnostic::new(Span { line, column }, error.message),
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

struct Loader<'a> {
    source: String,
    locations: Vec<Location>,
    next_line: usize,
    items: Vec<Item>,
    loaded: BTreeMap<PathBuf, Exports>,
    visiting: BTreeSet<PathBuf>,
    overlays: BTreeMap<PathBuf, (&'a Path, &'a str)>,
}

impl<'a> Loader<'a> {
    fn new(path: &Path, source: &str) -> Self {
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
            visiting: BTreeSet::from([file_identity(path)]),
            overlays: BTreeMap::new(),
        }
    }

    fn link(
        &mut self,
        program: &mut Program,
        path: &Path,
        output: Option<&Path>,
    ) -> Result<(), LocatedDiagnostic> {
        let imports = self.resolve(program, path, path, 0)?;
        if let Some(target) = output.and_then(|p| p.canonicalize().ok())
            && self.loaded.contains_key(&target)
        {
            return Err(LocatedDiagnostic::at_start(
                path,
                problem(format!(
                    "refusing to overwrite imported source {}",
                    target.display()
                )),
            ));
        }
        Namespace::apply(program, String::new(), imports, 0)
            .map_err(|error| LocatedDiagnostic::at_start(path, error))?;
        program.items.append(&mut self.items);
        Ok(())
    }

    fn read(
        &mut self,
        file: &Path,
        origin: &Path,
        depth: usize,
    ) -> Result<Exports, LocatedDiagnostic> {
        let identity = file_identity(file);
        if let Some(exports) = self.loaded.get(&identity) {
            return Ok(exports.clone());
        }
        let from_importer = |message| LocatedDiagnostic::at_start(origin, problem(message));
        if depth > 128 {
            return Err(from_importer("import nesting exceeds 128 modules".into()));
        }
        if !self.visiting.insert(identity.clone()) {
            return Err(from_importer(format!(
                "cyclic import of {}",
                identity.display()
            )));
        }
        let disk_source;
        let (path, source) = if let Some(&(path, source)) = self.overlays.get(&identity) {
            (path, source)
        } else {
            disk_source = std::fs::read_to_string(&identity)
                .map_err(|error| from_importer(format!("{}: {error}", identity.display())))?;
            (identity.as_path(), disk_source.as_str())
        };
        let mut module = parse(path, source)?;
        if !module.body.statements.is_empty() || module.body.tail.is_some() {
            return Err(LocatedDiagnostic::at_start(
                path,
                problem("imported module has executable top-level code"),
            ));
        }
        let names = self.resolve(&mut module, &identity, path, depth)?;
        self.source.push('\n');
        let offset = self.source.len();
        self.locations.push(Location {
            start: offset,
            line: self.next_line,
            path: path.to_path_buf(),
        });
        self.source.push_str(source);
        self.next_line += source.bytes().filter(|c| *c == b'\n').count() + 1;
        let prefix = format!("#m{}.", self.loaded.len());
        let exports = Namespace::apply(&mut module, prefix, names, offset)
            .map_err(|error| LocatedDiagnostic::at_start(path, error))?;
        self.items.extend(module.items);
        self.visiting.remove(&identity);
        self.loaded.insert(identity, exports.clone());
        Ok(exports)
    }

    fn resolve(
        &mut self,
        p: &mut Program,
        origin: &Path,
        document: &Path,
        depth: usize,
    ) -> Result<Imports, LocatedDiagnostic> {
        let mut map = Imports::new();
        for path in imports(p) {
            let exports = if let Some(b) = builtin(&path) {
                b
            } else {
                let mut file = origin.parent().unwrap_or(Path::new(".")).to_path_buf();
                for component in &path {
                    file.push(component);
                }
                file.set_extension("vita");
                self.read(&file, document, depth + 1)?
            };
            bind_import(&mut map, &path, exports)
                .map_err(|error| LocatedDiagnostic::at_start(document, error))?;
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

pub(super) fn compile_path(
    path: &Path,
    src: &str,
    output: Option<&Path>,
) -> Result<crate::Program, Diagnostic> {
    let mut program = parse(path, src).map_err(|error| error.for_compiler(path))?;
    let mut loader = Loader::new(path, src);
    loader
        .link(&mut program, path, output)
        .map_err(|error| error.for_compiler(path))?;
    crate::redesign::lower(program, &loader.source)
        .map_err(|error| loader.locate(error).for_compiler(path))
}

pub(crate) fn analyze(
    path: &Path,
    source: &str,
    overlays: &HashMap<PathBuf, String>,
    hovers: &mut Vec<crate::redesign::HoverInfo>,
) -> Result<(), crate::EditorDiagnostic> {
    let mut program = parse(path, source)?;
    let mut loader = Loader::new(path, source);
    loader.overlays = overlays
        .iter()
        .map(|(path, source)| (file_identity(path), (path.as_path(), source.as_str())))
        .collect();
    loader.link(&mut program, path, None)?;
    if program.body.statements.is_empty()
        && program.body.tail.is_none()
        && !program
            .items
            .iter()
            .any(|item| matches!(item, Item::Function(function) if function.name == "main"))
    {
        // Supply an entry point so the compiler can check a library on its own.
        program.items.push(Item::Function(Function {
            public: false,
            name: "main".into(),
            generics: Vec::new(),
            params: Vec::new(),
            return_type: None,
            body: Block {
                statements: Vec::new(),
                tail: None,
            },
        }));
    }
    crate::redesign::lower_with_hovers(program, &loader.source, hovers)
        .map(|_| ())
        .map_err(|error| loader.locate(error).into())
}
