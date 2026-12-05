pub use crate::redesign::HoverInfo as EditorHover;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct EditorAnalysis {
    pub hovers: Vec<EditorHover>,
    pub symbols: Vec<EditorSymbol>,
    pub diagnostic: Option<EditorDiagnostic>,
}

#[derive(Debug, Clone)]
pub struct EditorSymbol {
    pub start: usize,
    pub end: usize,
    pub declaration: std::sync::Arc<EditorDeclaration>,
}

#[derive(Debug)]
pub struct EditorDeclaration {
    pub label: String,
    pub documentation: String,
    pub target: EditorTarget,
    pub variable: bool,
}

#[derive(Debug)]
pub enum EditorTarget {
    Source {
        path: PathBuf,
        start: usize,
        end: usize,
    },
    Native {
        checkout: PathBuf,
        name: String,
    },
}

#[derive(Debug)]
pub struct EditorDiagnostic {
    pub path: PathBuf,
    pub start: usize,
    pub end: usize,
    pub message: String,
}

/// Check an editor buffer, reading imports from open buffers before falling
/// back to disk. All returned offsets are UTF-8 byte offsets within their file.
/// Hover ranges refer only to the entry buffer.
pub fn analyze_redesign_buffer(
    path: &Path,
    source: &str,
    overlays: &HashMap<PathBuf, String>,
) -> EditorAnalysis {
    let mut hovers = Vec::new();
    let mut symbols = Vec::new();
    let diagnostic =
        crate::redesign_prepare::analyze(path, source, overlays, &mut hovers, &mut symbols).err();
    hovers.retain(|hover| hover.start < hover.end && hover.end <= source.len());
    // Identifier tokens are disjoint. Prefer the checked call target on duplicate hits.
    symbols.reverse();
    symbols.sort_by_key(|s| (s.start, s.end));
    symbols.dedup_by_key(|s| (s.start, s.end));
    EditorAnalysis {
        hovers,
        symbols,
        diagnostic,
    }
}
