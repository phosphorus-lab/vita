mod editor;
#[cfg(target_os = "linux")]
mod incremental;
pub use vita_core::{diagnostic, ir};
pub mod driver;
pub mod interpreter;
pub use vita_codegen as llvm;
#[cfg(target_os = "linux")]
mod planet_build;
pub mod profile;
pub mod prove;
mod quad;
pub mod redesign;
mod redesign_prepare;
pub mod scalar_locals;
pub mod specialize;
mod stack_budget;
pub mod successor;
pub use vita_foundation::compile;

pub use diagnostic::Diagnostic;
pub use editor::{
    EditorAnalysis, EditorDeclaration, EditorDiagnostic, EditorHover, EditorSymbol, EditorTarget,
    analyze_redesign_buffer,
};
pub use ir::Program;

/// Check a redesign program and resolve imports relative to its source file.
pub fn compile_redesign_file(path: &std::path::Path) -> Result<Program, Diagnostic> {
    let source = std::fs::read_to_string(path).map_err(|error| {
        Diagnostic::new(
            diagnostic::Span { line: 1, column: 1 },
            format!("{}: {error}", path.display()),
        )
    })?;
    redesign_prepare::compile_path(path, &source, None, false)
}
