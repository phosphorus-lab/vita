use crate::diagnostic::{Diagnostic, Span};
use vita_parser::ast::*;
mod closures;
mod modules;
mod package_imports;
pub(crate) use package_imports::PackageImports;
mod spans;
mod stdlib;
pub(crate) use modules::{
    analyze, compile_inline, compile_path, compile_path_with_imports, prepare_path_with_imports,
};
pub(crate) const WRITE: &str = "stdlib::io::write";
pub(crate) const WRITELN: &str = "stdlib::io::writeln";

pub(crate) const STORAGE_COPY: &str = "stdlib::storage::copy";
pub(crate) const STORAGE_CLONE: &str = "stdlib::storage::clone";
pub(crate) const STORAGE_SAME: &str = "stdlib::storage::same";

pub(crate) const READ: &str = "stdlib::io::read";
pub(crate) const READLN: &str = "stdlib::io::readln";
pub(crate) const THREAD_COUNT: &str = "runtime::thread_abi::online_processors";
pub(crate) const SYNC_DISPATCH: &str = "runtime::sync_abi::dispatch";
pub(crate) const NORMALIZE_HEX: &str = "runtime::bytes_abi::normalize";
pub(crate) const CLOCK_GETTIME: &str = "runtime::time_abi::clock_gettime";
pub(crate) const CLOCK_NANOSLEEP: &str = "runtime::time_abi::clock_nanosleep";
pub(crate) const CLOCK_REQUIRE_READING: &str = "runtime::time_abi::require_reading";
pub(crate) const CLOCK_REQUIRE_RANGE: &str = "runtime::time_abi::require_range";
pub(crate) const HOST_TEXT: &str = "stdlib::host::text";
pub(crate) const HOST_BYTES: &str = "stdlib::host::bytes";
pub(crate) const C_TEXT: &str = "stdlib::c::text";
pub(crate) const READ_BUFFER: &str = "stdlib::c::read_buffer";
pub(crate) const WRITE_BUFFER: &str = "stdlib::c::write_buffer";
pub(crate) mod visit;

fn problem(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Span::new(1, 1), message)
}

pub(crate) fn prepare(mut program: Program) -> Result<Program, Diagnostic> {
    closures::lower(&mut program)?;
    Ok(program)
}

/// Internal linker names encode the defining file as `#m<ID>.`.
pub(crate) fn module_of(symbol: &str) -> Option<usize> {
    // A qualified method can mention a class from a different module.
    // Method ownership follows the receiver record.
    let symbol = symbol
        .strip_prefix("#method:")
        .and_then(|method| method.split_once(':'))
        .map_or(symbol, |(record, _)| record);
    symbol.match_indices("#m").find_map(|(i, _)| {
        let (id, _) = symbol[i + 2..].split_once('.')?;
        id.parse().ok()
    })
}
