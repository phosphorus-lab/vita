use std::path::Path;
use std::process::ExitCode;
use vita::driver;

const HELP: &str = "Usage: vitac [options] <file.vita>

Compile a Vita program for x86-64 GNU/Linux or a portable cross target.

Options:
  -o <file>       Write output to <file>.
  -c              Emit an object file (.o).
  -c --lib        Emit a library planet object without main.
  --target <triple>  Select a portable target for cross-compilation.
  --sysroot <path>  Select the target SDK or sysroot when cross-linking.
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
  --experimental-auto-gpu <target:arch>
                  Automatically offload verified floating-point loops with CPU fallback.
  --experimental-auto-parallel
                  Split verified independent loop iterations across up to eight CPUs when available.
  --no-proofs     Disable verified Vita optimizations.
  --c-lib <path>  Link a trusted C callback shared library into an executable.
  --rpath <path>  Add an ELF runtime search path (for example, '$ORIGIN').
  -h, --help      Display this help.
  --version       Display the compiler version.

The default output is an executable named after the source in the current directory.

Additional commands:
  vitac run <file> [--fuel <steps>] [--stack-mib <size>] [--c-lib <path>] [--experimental-auto-gpu <target:arch>] [-- <args>...]
                  Options may also precede the source file.
                                     Interpret a program, optionally loading a trusted C library.
  vitac check <file> [--lib]         Type-check a program or library.
  vitac lex '<source>'               Print tokens.
  vitac ir <file>                    Print Checked IR.
  vitac emit-llvm <file> [-o <file>] Emit LLVM IR.
  vitac gpu <file> <function> <nvidia|amd> <architecture> <output> [--emit-llvm]
                                     Compile a device-resident elementwise GPU kernel.
  vitac gpu-tensor <matmul|sum-rows> <f16|bf16|f32|f64> <nvidia|amd> <arch> <shape> <output> [--emit-llvm|--emit-device|<input.bin>...]
                                     Compile or run a tensor operation.
  vitac gpu-run <file> <function> <nvidia|amd> <architecture> <output.bin> <input.bin>...
                                     Compile and run a GPU kernel with binary float buffers.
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
        [command, rest @ ..] if matches!(command.as_str(), "gpu" | "gpu-run" | "gpu-tensor") => {
            match if command == "gpu" {
                vita::gpu::command(rest)
            } else if command == "gpu-tensor" {
                vita::gpu::tensor::command(rest)
            } else {
                vita::gpu::run_command(rest)
            } {
                Ok(()) => ExitCode::SUCCESS,
                Err(message) => {
                    eprintln!("{message}");
                    ExitCode::FAILURE
                }
            }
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
        _ => {
            let command = std::iter::once("build".to_owned())
                .chain(args)
                .collect::<Vec<_>>();
            execute(&command)
        }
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
