use crate::interpreter::{self, RuntimeError};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Frontend {
    Foundation,
    Redesign,
}

/// Shared file-oriented Checked IR command driver for both Vita frontends.
pub fn execute(arguments: &[String], frontend: Frontend) -> Result<(), (u8, String)> {
    if arguments == ["--version"] {
        println!("vita {} (experimental subset)", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if arguments.is_empty() || arguments == ["--help"] {
        println!(
            "Vita 0.0.1 experimental compiler\n\n  vita check <source>\n  vita ir <source>\n  vita run <source> [--fuel <steps>]\n  vita profile <source> -o <profile> [--fuel <steps>]\n  vita proofs <source> [--profile <profile>]\n  vita emit-llvm <source> [-o <file>] [--no-proofs] [--profile <profile>] [--freestanding]\n  vita build <source> -o <output> [-O0|-O2] [--no-proofs] [--profile <profile>] [--freestanding]\n\nNative target: x86_64-unknown-linux-gnu; build requires clang.\nbuild/emit-llvm apply verified loop-bounds/v1 and loop-successor/v1 rewrites unless --no-proofs is given.\n--profile proposes param-const/v1 specializations; each is verified, and a bad\nprofile only produces a warning and a baseline build.\n--freestanding emits no libc calls and builds an object file exporting `vita_main`;\nthe platform must provide vita_platform_write(ptr, len) and vita_platform_fail(ptr, len)."
        );
        return Ok(());
    }
    if arguments.len() < 2 {
        return Err(problem("expected a command and source path; see --help"));
    }
    let command = arguments[0].as_str();
    if !matches!(
        command,
        "check" | "ir" | "run" | "profile" | "proofs" | "emit-llvm" | "build"
    ) {
        return Err(problem("unknown command; see --help"));
    }
    if frontend == Frontend::Redesign && command == "profile" {
        return Err(problem("profiling is available on the foundation frontend"));
    }
    let source_path = &arguments[1];
    let mut output = None;
    let mut optimization = "-O2";
    let mut stage = None;
    let mut fuel = 1_000_000;
    let mut proofs = true;
    let mut profile_path: Option<&str> = None;
    let mut freestanding = false;
    let mut index = 2;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "-o" if matches!(command, "emit-llvm" | "build" | "profile") && output.is_none() => {
                index += 1;
                output = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| problem("missing output path"))?
                        .as_str(),
                );
            }
            "--fuel" if matches!(command, "run" | "profile") => {
                index += 1;
                fuel = arguments
                    .get(index)
                    .ok_or_else(|| problem("missing fuel budget"))?
                    .parse::<u64>()
                    .map_err(|_| problem("fuel must be an unsigned integer"))?;
            }
            "-S" | "-c" if command == "build" && frontend == Frontend::Redesign => {
                let option = arguments[index].as_str();
                if stage.is_some_and(|previous| previous != option) {
                    return Err(problem("choose either -S or -c"));
                }
                stage = Some(option);
            }
            "-O0" | "-O1" | "-O2" | "-O3" | "-Os" if command == "build" => {
                optimization = &arguments[index];
            }
            "--no-proofs" if matches!(command, "emit-llvm" | "build") => proofs = false,
            "--freestanding" if matches!(command, "emit-llvm" | "build") => freestanding = true,
            "--profile"
                if matches!(command, "emit-llvm" | "build" | "proofs")
                    && profile_path.is_none() =>
            {
                index += 1;
                profile_path = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| problem("missing profile path"))?
                        .as_str(),
                );
            }
            _ => {
                return Err(problem(format!(
                    "unsupported option `{}`",
                    arguments[index]
                )));
            }
        }
        index += 1;
    }
    if frontend == Frontend::Redesign && (freestanding || profile_path.is_some()) {
        return Err(problem("this frontend uses the hosted baseline backend"));
    }
    let default_output;
    if command == "build" && frontend == Frontend::Redesign && output.is_none() {
        let stem = Path::new(source_path)
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or_else(|| problem("cannot infer output name; specify -o <file>"))?;
        default_output = match stage {
            Some("-c") => format!("{stem}.o"),
            Some("-S") => format!("{stem}.s"),
            _ => stem.to_owned(),
        };
        output = Some(&default_output);
    }
    if matches!(command, "build" | "profile") && output.is_none() {
        return Err(problem(format!(
            "{command} requires an explicit -o output path"
        )));
    }
    if let Some(output) = output {
        let source =
            std::fs::canonicalize(source_path).map_err(|error| problem(error.to_string()))?;
        if Path::new(output).exists()
            && std::fs::canonicalize(output).map_err(|error| problem(error.to_string()))? == source
        {
            return Err(problem("refusing to overwrite the source file"));
        }
    }
    let source = std::fs::read_to_string(source_path)
        .map_err(|error| problem(format!("{source_path}: {error}")))?;
    let program = match frontend {
        Frontend::Foundation => crate::compile(&source),
        Frontend::Redesign => crate::redesign_prepare::compile_path(
            Path::new(source_path),
            &source,
            output.map(Path::new),
        ),
    }
    .map_err(|error| problem(format!("{source_path}:{error}")))?;
    let mut specializations = Vec::new();
    let mut certificates = Vec::new();
    let mut successors = Vec::new();
    let mut scalar_certificates = Vec::new();
    let want_proofs = command == "proofs" || proofs && matches!(command, "build" | "emit-llvm");
    let optimized = if !want_proofs {
        None
    } else if frontend == Frontend::Redesign {
        let (result, verified) = crate::scalar_locals::optimize(&program);
        scalar_certificates = verified;
        Some(result)
    } else {
        let mut specialized = None;
        if let Some(path) = profile_path {
            let parsed = std::fs::read_to_string(path)
                .map_err(|error| format!("{path}: {error}"))
                .and_then(|text| crate::profile::Profile::parse(&text, &program));
            match parsed {
                Ok(profile) => {
                    let candidates = crate::specialize::propose(&program, &profile);
                    let (result, accepted) = crate::specialize::apply(&program, &candidates);
                    specialized = Some(result);
                    specializations = accepted;
                }
                Err(message) => eprintln!(
                    "vita: warning: ignoring profile {path}: {message}; using the baseline build"
                ),
            }
        }
        let (result, bounds) = crate::prove::optimize(specialized.as_ref().unwrap_or(&program));
        let (result, verified) = crate::successor::optimize(&result);
        certificates = bounds;
        successors = verified;
        Some(result)
    };
    let native = optimized.as_ref().unwrap_or(&program);
    match command {
        "check" => {}
        "ir" => println!("{program:#?}"),
        "proofs" if frontend == Frontend::Redesign => {
            for certificate in &scalar_certificates {
                println!("{certificate}");
            }
            println!(
                "{} scalar allocation-elision certificate(s)",
                scalar_certificates.len()
            );
        }
        "proofs" => {
            for certificate in &specializations {
                println!("{certificate}");
            }
            for certificate in &certificates {
                println!("{certificate}");
            }
            println!("{} bounds check(s) removed", certificates.len());
            for certificate in &successors {
                println!("{certificate}");
            }
            println!("{} overflow check(s) removed", successors.len());
            if profile_path.is_some() {
                println!(
                    "{} guarded specialization(s) verified",
                    specializations.len()
                );
            }
        }
        "profile" => {
            let (result, printed, trace) = interpreter::observe(&program, fuel);
            print!("{printed}");
            if let Err(error) = &result {
                eprintln!("vita: note: profiled run ended with: {error}");
            }
            let profile = crate::profile::Profile::from_trace(&program, &trace);
            let output = output.unwrap();
            std::fs::write(output, profile.render())
                .map_err(|error| problem(format!("{output}: {error}")))?;
        }
        "run" => {
            let mut input = std::io::stdin().lock();
            let mut output = std::io::stdout().lock();
            let result = interpreter::execute_with_io(&program, fuel, &mut input, &mut |text| {
                let _ = output
                    .write_all(text.as_bytes())
                    .and_then(|()| output.flush());
            });
            match result {
                Ok(interpreter::Value::Unit) => {}
                Ok(value) => println!("{value}"),
                Err(error) => {
                    return Err((
                        if matches!(error, RuntimeError::Failure { .. }) {
                            70
                        } else {
                            2
                        },
                        error.to_string(),
                    ));
                }
            }
        }
        "emit-llvm" => {
            let llvm = crate::llvm::emit_for(native, freestanding);
            if let Some(output) = output {
                std::fs::write(output, llvm)
                    .map_err(|error| problem(format!("{output}: {error}")))?;
            } else {
                print!("{llvm}");
            }
        }
        "build" => {
            if !cfg!(all(
                target_arch = "x86_64",
                target_os = "linux",
                target_pointer_width = "64"
            )) {
                return Err(problem(
                    "native build currently requires an x86_64 Linux host",
                ));
            }
            let target = if freestanding {
                crate::llvm::FREESTANDING_TARGET
            } else {
                crate::llvm::TARGET
            };
            let mut clang = Command::new("clang");
            clang.args(["-target", target, "-x", "ir", "-", optimization]);
            if let Some(option) = stage {
                clang.arg(option);
            }
            if freestanding {
                clang.args(["-c", "-ffreestanding", "-fno-builtin", "-fPIC"]);
            }
            let mut child = clang
                .args(["-o", output.unwrap()])
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|error| problem(format!("cannot start clang: {error}")))?;
            let write_result = child
                .stdin
                .take()
                .unwrap()
                .write_all(crate::llvm::emit_for(native, freestanding).as_bytes());
            let status = child
                .wait()
                .map_err(|error| problem(format!("cannot wait for clang: {error}")))?;
            if !status.success() {
                return Err(problem(format!("clang failed with {status}")));
            }
            write_result
                .map_err(|error| problem(format!("cannot send LLVM IR to clang: {error}")))?;
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn problem(message: impl Into<String>) -> (u8, String) {
    (2, format!("vita: {}", message.into()))
}
