pub use crate::redesign::HoverInfo as EditorHover;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct EditorAnalysis {
    pub hovers: Vec<EditorHover>,
    pub diagnostic: Option<EditorDiagnostic>,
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
    let diagnostic = crate::redesign_prepare::analyze(path, source, overlays, &mut hovers).err();
    hovers.retain(|hover| hover.start < hover.end && hover.end <= source.len());
    EditorAnalysis { hovers, diagnostic }
}
