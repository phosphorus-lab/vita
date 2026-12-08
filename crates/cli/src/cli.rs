use std::path::Path;
use std::process::ExitCode;
use vita::driver;

const HELP: &str = "Usage: vitac [options] <file.vita>

Compile a Vita program for x86-64 GNU/Linux.

Options:
  -o <file>       Write output to <file>.
  -c              Emit an object file (.o).
  -c --lib        Emit a library planet object without main.
  -S              Emit an assembly file (.s).
  -O0, -O1, -O2, -O3, -Os
                  Set the native optimization level (default: -O2).
  --lto[=thin|full]    Optimize across planet boundaries at link time (--lto selects thin).
  --pgo-generate[=<dir>]  Build an executable that collects an LLVM profile.
  --pgo-use <file>     Use an indexed LLVM profile to optimize an executable.
  --incremental <dir>  Cache and link one object per planet in the build directory.
  --build-log[=<label>]  Report completed units and cache hits, optionally naming the target.
  --color=auto|always|never  Color build-log status words (default: auto).
  --native-source <file>  Include a C companion in an incremental build.
  --experimental-auto-parallel
                  Split verified independent loop iterations across up to eight CPUs when available.
  --no-proofs     Disable verified Vita optimizations.
  --c-lib <path>  Link a trusted C buffer shared library into an executable.
  -h, --help      Display this help.
  --version       Display the compiler version.

The default output is an executable named after the source in the current directory.

Additional commands:
  vitac run <file> [--fuel <steps>] [--stack-mib <size>] [--c-lib <path>] [-- <args>...]
                                     Interpret a program, optionally loading a trusted C library.
  vitac check <file> [--lib]         Type-check a program or library.
  vitac lex '<source>'               Print tokens.
  vitac ir <file>                    Print Checked IR.
  vitac emit-llvm <file> [-o <file>] Emit LLVM IR.
  vitac proofs <file>                Show verified optimizations.
  vitac build <file> [options]       Compile a program.";

fn main() -> ExitCode {
    let Ok(args) = std::env::args_os()
        .skip(1)
        .map(|arg| arg.into_string())
        .collect::<Result<Vec<_>, _>>()
    else {
        eprintln!("arguments must be valid UTF-8");
        return ExitCode::from(2);
    };
    match args.as_slice() {
        [option] if option == "--help" || option == "-h" => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        [option] if option == "--version" => {
            println!("vitac {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        [command, source] if command == "lex" => tokens(source),
        [command, ..]
            if matches!(
                command.as_str(),
                "check" | "ir" | "run" | "proofs" | "emit-llvm" | "build"
            ) =>
        {
            execute(&args)
        }
        [source]
            if !source.starts_with('-')
                && !source.ends_with(".vita")
                && !Path::new(source).is_file() =>
        {
            tokens(source)
        }
        [] => {
            eprintln!("{HELP}");
            ExitCode::from(2)
        }
        _ => match build_args(&args) {
            Ok(args) => execute(&args),
            Err(message) => {
                eprintln!("vitac: {message}");
                ExitCode::from(2)
            }
        },
    }
}

fn tokens(source: &str) -> ExitCode {
    match vita_parser::lex(source) {
        Ok(tokens) => {
            println!("Ok({tokens:?})");
            ExitCode::SUCCESS
        }
        Err(ch) => {
            eprintln!("unsupported character {ch:?}");
            ExitCode::FAILURE
        }
    }
}

fn execute(args: &[String]) -> ExitCode {
    match driver::execute_hosted_cli(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, message)) => {
            eprintln!("{message}");
            ExitCode::from(code)
        }
    }
}

// Accept compiler flags on either side of the source. The shared build driver
// validates option values and handles output paths for both invocation forms.
fn build_args(args: &[String]) -> Result<Vec<String>, String> {
    let mut source = None;
    let mut flags = Vec::new();
    let mut args = args.iter();
    let mut positional = false;
    while let Some(arg) = args.next() {
        if !positional && arg == "--" {
            positional = true;
        } else if !positional
            && matches!(
                arg.as_str(),
                "-o" | "--c-lib" | "--incremental" | "--native-source" | "--pgo-use"
            )
        {
            flags.push(arg.clone());
            flags.push(
                args.next()
                    .ok_or_else(|| format!("missing path after {arg}"))?
                    .clone(),
            );
        } else if !positional && arg.starts_with('-') {
            flags.push(arg.clone());
        } else if source.replace(arg.clone()).is_some() {
            return Err("expected a single source file".into());
        }
    }
    let mut command = vec!["build".to_string(), source.ok_or("expected a source file")?];
    command.extend(flags);
    Ok(command)
}
