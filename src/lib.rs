mod cross_target;
mod editor;
#[cfg(target_os = "linux")]
mod incremental;
pub use vita_core::{diagnostic, ir};
pub mod driver;
pub mod gpu;
pub mod interpreter;
pub use vita_codegen as llvm;
mod half;
#[cfg(target_os = "linux")]
mod planet_build;
pub mod profile;
pub mod prove;
mod quad;
pub mod range;
pub mod redesign;
mod redesign_prepare;
pub mod scalar_abi;
pub mod scalar_locals;
pub mod specialize;
mod stack_budget;
pub mod successor;

pub use diagnostic::Diagnostic;
pub use editor::{
    EditorAnalysis, EditorDeclaration, EditorDiagnostic, EditorHover, EditorSymbol, EditorTarget,
    analyze_redesign_buffer,
};
pub use ir::Program;

/// Both native build paths use the same verified calling conventions and local
/// promotion. Function indices in the input remain valid in the output.
pub(crate) struct NativeLowering {
    program: Program,
    abi: Vec<scalar_abi::Certificate>,
    locals: Vec<scalar_locals::Certificate>,
    ranges: Vec<range::Certificate>,
    guarded_ranges: Vec<range::guarded::Certificate>,
}

impl NativeLowering {
    fn optimize(
        (lowered, abi): (Program, Vec<scalar_abi::Certificate>),
        mut units: Vec<usize>,
        library: bool,
    ) -> Self {
        if !units.is_empty() {
            for proof in &abi {
                units.push(units[proof.source]);
            }
        }
        let (program, locals) = scalar_locals::optimize(&lowered);
        let (program, ranges) = range::optimize(&program, &units, library);
        let (program, guarded_ranges) = range::guarded::optimize(&program, &units);
        Self {
            program,
            abi,
            locals,
            ranges,
            guarded_ranges,
        }
    }
}

/// Check a redesign program and resolve imports relative to its source file.
pub fn compile_redesign_file(path: &std::path::Path) -> Result<Program, Diagnostic> {
    let source = std::fs::read_to_string(path).map_err(|error| {
        Diagnostic::new(
            diagnostic::Span::new(1, 1),
            format!("{}: {error}", path.display()),
        )
    })?;
    redesign_prepare::compile_path(path, &source, None, false)
}
