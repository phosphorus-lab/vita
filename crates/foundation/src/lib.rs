use vita_core::{diagnostic, ir};
mod bootstrap;
mod check;
mod syntax;
pub use bootstrap::compile_bootstrap;

pub fn compile(source: &str) -> Result<ir::Program, diagnostic::Diagnostic> {
    check::check(syntax::parse(source)?)
}
