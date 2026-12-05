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
}

impl Document {
    fn update(&mut self, text: &str, version: i64) {
        self.lines = LineIndex::new(text);
        self.text = text.to_owned();
        self.version = version;
        self.hovers.clear();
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
        let Some(hit) = doc
            .hovers
            .iter()
            .filter(|h| h.start <= offset && offset < h.end)
            .min_by_key(|h| h.end - h.start)
        else {
            return Value::Null;
        };
        json!({
            "contents": {"kind":"plaintext", "value":hit.ty},
            "range":doc.lines.range(&doc.text, hit.start, hit.end)
        })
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
