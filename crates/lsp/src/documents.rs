use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use url::Url;
use vita::redesign::HoverInfo;

#[derive(Default)]
pub(crate) struct Documents {
    open: BTreeMap<String, Document>,
    next_scratch: u64,
    // Published params include the document version, so that clear notifications
    // and notifications for edits with identical errors carry the current version.
    published: BTreeMap<String, Value>,
}

struct Document {
    path: PathBuf,
    version: i64,
    text: String,
    lines: LineIndex,
    hovers: Vec<HoverInfo>,
    symbols: Vec<vita::EditorSymbol>,
}

impl Document {
    fn symbol_at(&self, offset: usize) -> Option<&vita::EditorSymbol> {
        let end = self.symbols.partition_point(|s| s.start <= offset);
        self.symbols[..end].last().filter(|s| offset < s.end)
    }

    fn update(&mut self, text: &str, version: i64) {
        self.lines = LineIndex::new(text);
        self.text = text.to_owned();
        self.version = version;
        self.hovers.clear();
        self.symbols.clear();
    }
}

impl Documents {
    pub(crate) fn open(&mut self, uri: &str, text: &str, version: i64) -> Vec<Value> {
        let Ok(url) = Url::parse(uri) else {
            return vec![];
        };
        let path = match url.scheme() {
            "file" => match url.to_file_path() {
                Ok(path) => path,
                Err(_) => return vec![],
            },
            "untitled" => {
                // An analysis identity only. No temporary file is created or saved.
                self.next_scratch += 1;
                std::env::temp_dir()
                    .join(format!("vita-lsp-{}", std::process::id()))
                    .join(format!("untitled-{}.vita", self.next_scratch))
            }
            _ => return vec![],
        };
        self.open.insert(
            uri.to_owned(),
            Document {
                path,
                version,
                lines: LineIndex::new(text),
                text: text.to_owned(),
                hovers: vec![],
                symbols: vec![],
            },
        );
        self.refresh()
    }

    pub(crate) fn change(&mut self, uri: &str, text: &str, version: i64) -> Vec<Value> {
        let Some(doc) = self.open.get_mut(uri) else {
            return vec![];
        };
        if version <= doc.version {
            return vec![];
        }
        doc.update(text, version);
        self.refresh()
    }

    pub(crate) fn save(&mut self, uri: &str) -> Vec<Value> {
        if self.open.contains_key(uri) {
            self.refresh()
        } else {
            vec![]
        }
    }

    pub(crate) fn close(&mut self, uri: &str) -> Vec<Value> {
        if self.open.remove(uri).is_some() {
            self.refresh()
        } else {
            vec![]
        }
    }

    pub(crate) fn hover(&self, uri: &str, line: u64, character: u64) -> Value {
        let Some(doc) = self.open.get(uri) else {
            return Value::Null;
        };
        let Some(offset) = doc.lines.byte(&doc.text, line, character) else {
            return Value::Null;
        };
        let ty = doc
            .hovers
            .iter()
            .filter(|h| h.start <= offset && offset < h.end)
            .min_by_key(|h| h.end - h.start);
        if let Some(symbol) = doc.symbol_at(offset) {
            let decl = &symbol.declaration;
            let mut detail = decl.label.clone();
            if decl.variable
                && let Some(ty) = ty
            {
                if !detail.contains(": ") {
                    detail.push_str(": ");
                    detail.push_str(&ty.ty);
                } else if !detail.ends_with(&format!(": {}", ty.ty)) {
                    detail.push_str(&format!(" (inferred {})", ty.ty));
                }
            }
            if !decl.documentation.is_empty() {
                detail.push_str("\n\n");
                detail.push_str(&decl.documentation);
            }
            return json!({"contents":{"kind":"plaintext","value":detail},
                "range":doc.lines.range(&doc.text, symbol.start, symbol.end)});
        }
        ty.map_or(Value::Null, |h| {
            json!({"contents":{"kind":"plaintext","value":h.ty},
            "range":doc.lines.range(&doc.text,h.start,h.end)})
        })
    }

    pub(crate) fn definition(&self, uri: &str, line: u64, character: u64) -> Value {
        let Some(doc) = self.open.get(uri) else {
            return Value::Null;
        };
        let Some(symbol) = doc
            .lines
            .byte(&doc.text, line, character)
            .and_then(|i| doc.symbol_at(i))
        else {
            return Value::Null;
        };
        match &symbol.declaration.target {
            vita::EditorTarget::Source { path, start, end } => {
                for (uri, target) in &self.open {
                    if target.path == *path || identity(&target.path) == identity(path) {
                        return json!({"uri":uri,"range":target.lines.range(&target.text,*start,*end)});
                    }
                }
                let Ok(text) = std::fs::read_to_string(path) else {
                    return Value::Null;
                };
                disk_location(path, &text, *start, *end)
            }
            vita::EditorTarget::Native { checkout, name } => native_definition(checkout, name),
        }
    }

    fn refresh(&mut self) -> Vec<Value> {
        // An edit to one file can change any importing buffer, including transitive imports.
        let overlays: HashMap<_, _> = self
            .open
            .values()
            .map(|doc| (doc.path.clone(), doc.text.clone()))
            .collect();
        let uris: HashMap<_, _> = self
            .open
            .iter()
            .map(|(uri, doc)| (identity(&doc.path), uri.clone()))
            .collect();
        let mut errors = Vec::new();
        for doc in self.open.values_mut() {
            let analysis = vita::analyze_redesign_buffer(&doc.path, &doc.text, &overlays);
            doc.hovers = analysis.hovers;
            doc.symbols = analysis.symbols;
            errors.extend(analysis.diagnostic);
        }
        let mut diagnostics: BTreeMap<String, Vec<Value>> =
            self.open.keys().map(|uri| (uri.clone(), vec![])).collect();
        for error in errors {
            let uri = uris
                .get(&identity(&error.path))
                .cloned()
                .or_else(|| Url::from_file_path(&error.path).ok().map(String::from));
            let Some(uri) = uri else { continue };
            let range = if let Some(doc) = self.open.get(&uri) {
                doc.lines.range(&doc.text, error.start, error.end)
            } else if let Ok(text) = std::fs::read_to_string(&error.path) {
                LineIndex::new(&text).range(&text, error.start, error.end)
            } else {
                json!({"start":{"line":0,"character":0},"end":{"line":0,"character":0}})
            };
            let diagnostic =
                json!({"range":range, "severity":1, "source":"vitac", "message":error.message});
            let entries = diagnostics.entry(uri).or_default();
            if !entries.contains(&diagnostic) {
                entries.push(diagnostic);
            }
        }

        let mut updates = Vec::new();
        let keys: BTreeSet<_> = diagnostics
            .keys()
            .chain(self.published.keys())
            .cloned()
            .collect();
        for uri in keys {
            let current = diagnostics.remove(&uri);
            let mut params = json!({"uri":uri, "diagnostics":current.as_deref().unwrap_or(&[])});
            if let Some(doc) = self.open.get(&uri) {
                params["version"] = json!(doc.version);
            }
            if self.published.get(&uri) != Some(&params) {
                updates.push(json!({"jsonrpc":"2.0", "method":"textDocument/publishDiagnostics", "params":&params}));
            }
            if current.is_some() {
                self.published.insert(uri, params);
            } else {
                self.published.remove(&uri);
            }
        }
        updates
    }
}

fn disk_location(path: &Path, text: &str, start: usize, end: usize) -> Value {
    Url::from_file_path(path).map_or(
        Value::Null,
        |uri| json!({"uri":uri.as_str(),"range":LineIndex::new(text).range(text,start,end)}),
    )
}

// A bootstrap leaf can have a hand-written LLVM definition. Search definitions only;
// declarations, calls, and generated wrappers without a source location are not targets.
fn native_definition(checkout: &Path, name: &str) -> Value {
    let Ok(entries) = std::fs::read_dir(checkout.join("crates/codegen/src")) else {
        return Value::Null;
    };
    let needle = format!("@__vita_raw_{name}(");
    let mut result = Value::Null;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "ll") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (offset, _) in text.match_indices(&needle) {
            if text[..offset]
                .rsplit('\n')
                .next()
                .unwrap_or("")
                .trim_start()
                .starts_with("define ")
            {
                if !result.is_null() {
                    return Value::Null;
                }
                result = disk_location(&path, &text, offset + 1, offset + needle.len() - 1);
            }
        }
    }
    result
}

fn identity(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// Source spans use UTF-8 bytes. LSP clients use lines and UTF-16 code units.
struct LineIndex(Vec<usize>);

impl LineIndex {
    fn new(text: &str) -> Self {
        let mut starts = vec![0];
        let mut bytes = text.bytes().enumerate().peekable();
        while let Some((i, byte)) = bytes.next() {
            if byte == b'\r' {
                let end = bytes.next_if(|(_, b)| *b == b'\n').map_or(i, |(lf, _)| lf);
                starts.push(end + 1);
            } else if byte == b'\n' {
                starts.push(i + 1);
            }
        }
        Self(starts)
    }

    fn line<'a>(&self, text: &'a str, index: usize) -> Option<&'a str> {
        let start = *self.0.get(index)?;
        let end = self.0.get(index + 1).copied().unwrap_or(text.len());
        Some(text[start..end].trim_end_matches(['\r', '\n']))
    }

    fn byte(&self, text: &str, line: u64, character: u64) -> Option<usize> {
        let line = usize::try_from(line).ok()?;
        let mut units = 0;
        let content = self.line(text, line)?;
        for (i, ch) in content.char_indices() {
            if units == character {
                return Some(self.0[line] + i);
            }
            units += ch.len_utf16() as u64;
            if units > character {
                return None;
            }
        }
        Some(self.0[line] + content.len())
    }

    fn position(&self, text: &str, offset: usize) -> Value {
        let offset = text.floor_char_boundary(offset.min(text.len()));
        let line = self.0.partition_point(|&start| start <= offset) - 1;
        let content = self.line(text, line).unwrap();
        let n = (offset - self.0[line]).min(content.len());
        json!({"line":line,"character":content[..n].encode_utf16().count()})
    }

    fn range(&self, text: &str, start: usize, end: usize) -> Value {
        json!({"start":self.position(text, start), "end":self.position(text,end.max(start))})
    }
}
