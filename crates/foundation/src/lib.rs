use vita_core::{diagnostic, ir};
mod bootstrap;
mod check;
mod syntax;
pub use bootstrap::{compile_bootstrap, compile_bootstrap_with_local_types};

pub fn compile(source: &str) -> Result<ir::Program, diagnostic::Diagnostic> {
    check::check(syntax::parse(source)?)
}
