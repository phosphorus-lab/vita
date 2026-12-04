use crate::diagnostic::{Diagnostic, Span};
use std::path::Path;
use vita_parser::ast::*;
mod closures;
mod modules;
pub(crate) use modules::analyze;
pub(crate) const WRITE: &str = "stdlib::io::write";
pub(crate) const WRITELN: &str = "stdlib::io::writeln";

pub(crate) const READ: &str = "stdlib::io::read";
pub(crate) const READLN: &str = "stdlib::io::readln";
pub(crate) mod visit;

fn problem(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Span { line: 1, column: 1 }, message)
}

pub(crate) fn compile_path(
    path: &Path,
    source: &str,
    output: Option<&Path>,
) -> Result<crate::Program, Diagnostic> {
    modules::compile_path(path, source, output)
}

pub(crate) fn prepare(mut program: Program) -> Result<Program, Diagnostic> {
    modules::resolve_inline(&mut program)?;
    closures::lower(&mut program)?;
    Ok(program)
}

/// Internal linker names encode the defining file as `#m<ID>.`.
pub(crate) fn module_of(symbol: &str) -> Option<usize> {
    symbol.match_indices("#m").find_map(|(i, _)| {
        let (id, _) = symbol[i + 2..].split_once('.')?;
        id.parse().ok()
    })
}
