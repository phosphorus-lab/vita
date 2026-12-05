use crate::diagnostic::{Diagnostic, Span};
use vita_parser::ast::*;
mod closures;
mod modules;
mod package_imports;
mod spans;
mod stdlib;
pub(crate) use modules::{analyze, compile_inline, compile_path, prepare_path};
pub(crate) const WRITE: &str = "stdlib::io::write";
pub(crate) const WRITELN: &str = "stdlib::io::writeln";

pub(crate) const STORAGE_COPY: &str = "stdlib::storage::copy";
pub(crate) const STORAGE_CLONE: &str = "stdlib::storage::clone";
pub(crate) const STORAGE_SAME: &str = "stdlib::storage::same";

pub(crate) const READ: &str = "stdlib::io::read";
pub(crate) const READLN: &str = "stdlib::io::readln";
pub(crate) const HOST_TEXT: &str = "stdlib::host::text";
pub(crate) const C_TEXT: &str = "stdlib::c::text";
pub(crate) const READ_BUFFER: &str = "stdlib::c::read_buffer";
pub(crate) const WRITE_BUFFER: &str = "stdlib::c::write_buffer";
pub(crate) mod visit;

fn problem(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Span { line: 1, column: 1 }, message)
}

pub(crate) fn prepare(mut program: Program) -> Result<Program, Diagnostic> {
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
