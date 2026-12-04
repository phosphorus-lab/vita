use std::path::Path;
use std::process::ExitCode;
use vita::driver::{self, Frontend};

const HELP: &str = "Usage: vitac [options] <file.vita>

Compile a Vita program for x86-64 GNU/Linux.

Options:
  -o <file>       Write output to <file>.
  -c              Emit an object file (.o).
  -S              Emit an assembly file (.s).
  -O0, -O1, -O2, -O3, -Os
                  Set the native optimization level (default: -O2).
  --no-proofs     Disable verified Vita optimizations.
  -h, --help      Display this help.
  --version       Display the compiler version.

The default output is an executable named after the source in the current directory.

Additional commands:
  vitac run <file> [--fuel <steps>]  Interpret a program.
  vitac check <file>                 Type-check a program.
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
    match driver::execute(args, Frontend::Redesign) {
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
        } else if !positional && arg == "-o" {
            flags.push(arg.clone());
            flags.push(args.next().ok_or("missing output path after -o")?.clone());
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
