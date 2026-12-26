use crate::cross_target::CrossTarget;
use crate::interpreter::{self, RuntimeError};
use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Clone, Copy)]
pub(crate) enum Lto {
    Off,
    Thin,
    Full,
}

impl Lto {
    pub(crate) fn flag(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Thin => Some("-flto=thin"),
            Self::Full => Some("-flto=full"),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Pgo<'a> {
    Off,
    Generate(Option<&'a Path>),
    Use(&'a Path),
}

#[derive(Clone, Copy)]
pub(crate) struct Optimization<'a> {
    pub level: &'a str,
    pub lto: Lto,
    pub pgo: Pgo<'a>,
}

impl Optimization<'_> {
    pub(crate) fn needs_planets(self) -> bool {
        self.lto.flag().is_some() || !matches!(self.pgo, Pgo::Off)
    }
}

/// Execute a file-oriented compiler command. The hosted standard library can
/// exit the current process on behalf of a guest during `run`.
pub fn execute_hosted_cli(arguments: &[String]) -> Result<(), (u8, String)> {
    let Some((command, arguments)) = arguments.split_first() else {
        return Err(problem("expected a command and source path; see --help"));
    };
    let command = command.as_str();
    if !matches!(
        command,
        "check" | "ir" | "run" | "proofs" | "emit-llvm" | "build"
    ) {
        return Err(problem("unknown command; see --help"));
    }
    let mut source_path = None;
    let mut imports = None;
    let mut output = None;
    let mut library = false;
    let mut optimization = Optimization {
        level: "-O2",
        lto: Lto::Off,
        pgo: Pgo::Off,
    };
    let mut stage = None;
    let mut target = None;
    let mut sysroot = None;
    let mut fuel = u64::MAX;
    let mut stack_size = 128 * 1024 * 1024;
    let mut proofs = true;
    let mut auto_parallel = false;
    let mut auto_gpu = None;
    let mut c_library_path = None;
    let mut runpath = None;
    let mut cache_dir = None;
    let mut build_log = None;
    let mut color = None;
    let mut native_source = None;
    let mut guest_args = &[][..];
    let mut index = 0;
    while index < arguments.len() {
        match arguments[index].as_str() {
            "--manifest-imports" if imports.is_none() => imports = Some(Default::default()),
            arg if imports.is_none() && arg.starts_with("--venus-imports=") => {
                imports = Some(
                    crate::redesign_prepare::PackageImports::from_argument(
                        &arg["--venus-imports=".len()..],
                    )
                    .map_err(problem)?,
                );
            }
            "--" if command == "run" => {
                guest_args = &arguments[index + 1..];
                break;
            }
            "--" => {
                let [path] = &arguments[index + 1..] else {
                    return Err(problem("expected one source path after --"));
                };
                if source_path.replace(path.as_str()).is_some() {
                    return Err(problem("expected a single source file"));
                }
                break;
            }
            "-o" if matches!(command, "emit-llvm" | "build") && output.is_none() => {
                index += 1;
                output = Some(
                    arguments
                        .get(index)
                        .ok_or_else(|| problem("missing output path"))?
                        .as_str(),
                );
            }
            option
                if matches!(command, "build" | "emit-llvm")
                    && (option == "--target" || option.starts_with("--target=")) =>
            {
                if target.is_some() {
                    return Err(problem("duplicate --target"));
                }
                let triple = if let Some(triple) = option.strip_prefix("--target=") {
                    triple
                } else {
                    index += 1;
                    arguments
                        .get(index)
                        .map(String::as_str)
                        .ok_or_else(|| problem("missing target triple"))?
                };
                target = Some(CrossTarget::parse(triple).map_err(problem)?);
            }
            option
                if command == "build"
                    && (option == "--sysroot" || option.starts_with("--sysroot=")) =>
            {
                if sysroot.is_some() {
                    return Err(problem("duplicate --sysroot"));
                }
                let path = if let Some(path) = option.strip_prefix("--sysroot=") {
                    path
                } else {
                    index += 1;
                    arguments
                        .get(index)
                        .map(String::as_str)
                        .ok_or_else(|| problem("missing sysroot path"))?
                };
                if path.is_empty() || path.starts_with('-') {
                    return Err(problem("missing sysroot path"));
                }
                sysroot = Some(path);
            }
            "--lib" if matches!(command, "check" | "build") => library = true,
            "--experimental-auto-gpu" if matches!(command, "run" | "build" | "emit-llvm") => {
                if auto_gpu.is_some() {
                    return Err(problem("duplicate GPU offload configuration"));
                }
                index += 1;
                let specification = arguments
                    .get(index)
                    .ok_or_else(|| problem("missing GPU offload target"))?;
                auto_gpu = Some(crate::gpu::AutoGpu::parse(specification).map_err(problem)?);
            }
            "--fuel" if command == "run" => {
                index += 1;
                fuel = arguments
                    .get(index)
                    .ok_or_else(|| problem("missing fuel budget"))?
                    .parse::<u64>()
                    .map_err(|_| problem("fuel must be an unsigned integer"))?;
            }
            "--stack-mib" if command == "run" => {
                index += 1;
                stack_size = arguments
                    .get(index)
                    .ok_or_else(|| problem("missing interpreter stack size in MiB"))?
                    .parse::<usize>()
                    .ok()
                    .filter(|size| *size > 0)
                    .and_then(|size| size.checked_mul(1024 * 1024))
                    .ok_or_else(|| {
                        problem("interpreter stack size must be a positive number of MiB")
                    })?;
            }
            "-S" | "-c" if command == "build" => {
                let option = arguments[index].as_str();
                if stage.is_some_and(|previous| previous != option) {
                    return Err(problem("choose either -S or -c"));
                }
                stage = Some(option);
            }
            "-O0" | "-O1" | "-O2" | "-O3" | "-Os" if command == "build" => {
                optimization.level = &arguments[index];
            }
            option @ ("--lto" | "--lto=thin" | "--lto=full") if command == "build" => {
                if !matches!(optimization.lto, Lto::Off) {
                    return Err(problem("duplicate --lto"));
                }
                optimization.lto = if option == "--lto=full" {
                    Lto::Full
                } else {
                    Lto::Thin
                };
            }
            option if command == "build" && option.starts_with("--lto=") => {
                return Err(problem("expected --lto=thin or --lto=full"));
            }
            option
                if command == "build"
                    && (option == "--pgo-generate"
                        || option.starts_with("--pgo-generate=")
                        || option == "--pgo-use"
                        || option.starts_with("--pgo-use=")) =>
            {
                if !matches!(optimization.pgo, Pgo::Off) {
                    return Err(problem("choose either --pgo-generate or --pgo-use"));
                }
                optimization.pgo = if option == "--pgo-generate" {
                    Pgo::Generate(None)
                } else if let Some(directory) = option.strip_prefix("--pgo-generate=") {
                    if directory.is_empty() {
                        return Err(problem("missing profile output directory"));
                    }
                    Pgo::Generate(Some(Path::new(directory)))
                } else {
                    let path = if option == "--pgo-use" {
                        index += 1;
                        arguments
                            .get(index)
                            .map(String::as_str)
                            .filter(|path| !path.starts_with('-'))
                            .unwrap_or_default()
                    } else {
                        option.strip_prefix("--pgo-use=").unwrap_or_default()
                    };
                    if path.is_empty() {
                        return Err(problem(
                            "missing path after --pgo-use (expected profile data)",
                        ));
                    }
                    Pgo::Use(Path::new(path))
                };
            }
            "--experimental-auto-parallel" if matches!(command, "emit-llvm" | "build") => {
                auto_parallel = true
            }
            "--no-proofs" if matches!(command, "emit-llvm" | "build") => proofs = false,
            "--c-lib" if matches!(command, "run" | "build") && c_library_path.is_none() => {
                index += 1;
                c_library_path = Some(
                    arguments
                        .get(index)
                        .filter(|path| !path.starts_with('-'))
                        .ok_or_else(|| problem("missing shared-library path after --c-lib"))?,
                );
            }
            option
                if command == "build"
                    && (option == "--rpath" || option.starts_with("--rpath=")) =>
            {
                if runpath.is_some() {
                    return Err(problem("duplicate --rpath"));
                }
                let path = if let Some(path) = option.strip_prefix("--rpath=") {
                    path
                } else {
                    index += 1;
                    arguments
                        .get(index)
                        .map(String::as_str)
                        .filter(|path| !path.starts_with('-'))
                        .unwrap_or_default()
                };
                if path.is_empty() {
                    return Err(problem("missing path after --rpath"));
                }
                runpath = Some(path);
            }
            option if command == "build" && option.starts_with("--color=") => {
                color = match option {
                    "--color=auto" => None,
                    "--color=always" => Some(true),
                    "--color=never" => Some(false),
                    _ => return Err(problem("expected --color=auto, always or never")),
                };
            }
            "--build-log" if command == "build" => {
                build_log = Some("");
            }
            arg if command == "build" && arg.starts_with("--build-log=") => {
                build_log = arg.strip_prefix("--build-log=");
            }
            option @ ("--incremental" | "--native-source") if command == "build" => {
                let slot = if option == "--incremental" {
                    &mut cache_dir
                } else {
                    &mut native_source
                };
                if slot.is_some() {
                    return Err(problem(format!("duplicate {option}")));
                }
                index += 1;
                *slot = Some(Path::new(
                    arguments
                        .get(index)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| problem(format!("missing path after {option}")))?,
                ));
            }
            path if !path.starts_with('-') => {
                if source_path.replace(path).is_some() {
                    return Err(problem("expected a single source file"));
                }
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
    let source_path = source_path.ok_or_else(|| problem("expected a source file"))?;
    let cross_target = target.flatten();
    if sysroot.is_some() && cross_target.is_none() {
        return Err(problem(
            "--sysroot requires an explicit portable cross target",
        ));
    }
    if cross_target.is_some()
        && (library
            || cache_dir.is_some()
            || optimization.needs_planets()
            || auto_parallel
            || c_library_path.is_some()
            || runpath.is_some()
            || native_source.is_some())
    {
        return Err(problem(
            "portable target builds do not yet support split planets, LTO, PGO, parallel workers or C libraries",
        ));
    }
    if optimization.needs_planets() && stage.is_some() {
        return Err(problem("--lto and PGO require an executable build"));
    }
    if auto_parallel && (!proofs || library) {
        return Err(problem(
            "--experimental-auto-parallel requires a hosted program with proofs enabled",
        ));
    }
    if auto_gpu.is_some()
        && command != "run"
        && (cross_target.is_some()
            || library
            || cache_dir.is_some()
            || optimization.needs_planets()
            || stage.is_some()
            || !proofs)
    {
        return Err(problem(
            "native GPU offload requires a regular hosted executable or LLVM emission with proofs enabled",
        ));
    }
    if command == "build" && library && stage != Some("-c") {
        return Err(problem("use -c --lib to emit a library object"));
    }
    if library && native_source.is_some() {
        return Err(problem(
            "--native-source is only supported for executable targets",
        ));
    }
    if cache_dir.is_some() && stage.is_some() && !library {
        return Err(problem("--incremental requires an executable build"));
    }
    if build_log.is_some() && cache_dir.is_none() {
        return Err(problem("--build-log requires --incremental"));
    }
    if native_source.is_some() && cache_dir.is_none() {
        return Err(problem("--native-source requires --incremental"));
    }
    if c_library_path.is_some() && stage.is_some() {
        return Err(problem("--c-lib requires an executable build"));
    }
    if runpath.is_some() && stage.is_some() {
        return Err(problem("--rpath requires an executable build"));
    }
    let c_library = c_library_path
        .map(|path| {
            let absolute = std::fs::canonicalize(path)
                .map_err(|error| problem(format!("C library {path}: {error}")))?;
            if !absolute.is_file() {
                return Err(problem(format!("C library {path} is not a file")));
            }
            Ok(absolute)
        })
        .transpose()?;
    let link_library = c_library_path
        .map(std::path::absolute)
        .transpose()
        .map_err(|error| problem(format!("cannot resolve C library path: {error}")))?;
    let default_output;
    if command == "build" && output.is_none() {
        let stem = Path::new(source_path)
            .file_stem()
            .and_then(|name| name.to_str())
            .ok_or_else(|| problem("cannot infer output name; specify -o <file>"))?;
        default_output = match stage {
            Some("-c") => format!("{stem}.o"),
            Some("-S") => format!("{stem}.s"),
            _ if cross_target.is_some_and(CrossTarget::windows) => format!("{stem}.exe"),
            _ => stem.to_owned(),
        };
        output = Some(&default_output);
    }
    if let Some(output) = output {
        let source =
            std::fs::canonicalize(source_path).map_err(|error| problem(error.to_string()))?;
        if Path::new(output).exists() {
            let destination =
                std::fs::canonicalize(output).map_err(|error| problem(error.to_string()))?;
            if destination == source {
                return Err(problem("refusing to overwrite the source file"));
            }
            if native_source.and_then(|p| p.canonicalize().ok()).as_ref() == Some(&destination) {
                return Err(problem("refusing to overwrite the native source"));
            }
            if let Pgo::Use(path) = optimization.pgo
                && path.canonicalize().ok().as_ref() == Some(&destination)
            {
                return Err(problem("refusing to overwrite the merged profile"));
            }
            if c_library.as_ref() == Some(&destination) {
                return Err(problem("refusing to overwrite the C library"));
            }
        }
    }
    let source = std::fs::read_to_string(source_path)
        .map_err(|error| problem(format!("{source_path}: {error}")))?;
    #[cfg(target_os = "linux")]
    let temporary_cache;
    #[cfg(target_os = "linux")]
    if cross_target.is_none()
        && cache_dir.is_none()
        && command == "build"
        && stage.is_none()
        && (optimization.needs_planets() || crate::incremental::has_bundled_objects())
    {
        temporary_cache =
            crate::incremental::TempDir::new(&std::env::temp_dir()).map_err(problem)?;
        cache_dir = Some(&temporary_cache.0);
    }
    if cache_dir.is_some() || (command == "build" && (library || optimization.needs_planets())) {
        #[cfg(not(target_os = "linux"))]
        return Err(problem("planet object builds require a Linux host"));
        #[cfg(target_os = "linux")]
        return crate::planet_build::Options {
            output: Path::new(output.expect("native build has an output path")),
            cache: cache_dir,
            build_log: build_log.map(|label| crate::incremental::BuildLog {
                label,
                color: color.unwrap_or_else(|| std::io::stderr().is_terminal())
                    && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
                    && std::env::var_os("TERM").as_deref() != Some(std::ffi::OsStr::new("dumb")),
            }),
            optimization,
            auto_parallel,
            proofs,
            library,
            native_source,
            c_library: link_library.as_deref(),
            runpath,
        }
        .build(Path::new(source_path), &source, imports.unwrap_or_default())
        .map_err(problem);
    }
    if command == "check"
        && let Some(module) = crate::llvm::bootstrap::modules::for_path(Path::new(source_path))
    {
        module.check(&source, &|_, _, _| {}).map_err(|e| {
            problem(if e.path.is_some() {
                e.to_string()
            } else {
                format!("{source_path}:{e}")
            })
        })?;
        return Ok(());
    }
    let program = crate::redesign_prepare::compile_path_with_imports(
        Path::new(source_path),
        &source,
        output.map(Path::new),
        library,
        imports.unwrap_or_default(),
    )
    .map_err(|error| {
        problem(if error.path.is_some() {
            error.to_string()
        } else {
            format!("{source_path}:{error}")
        })
    })?;
    let want_proofs = command == "proofs" || proofs && matches!(command, "build" | "emit-llvm");
    let optimized = want_proofs.then(|| {
        crate::NativeLowering::optimize(crate::scalar_abi::optimize(&program), Vec::new(), false)
    });
    let native = optimized
        .as_ref()
        .map_or(&program, |lowered| &lowered.program);
    let lowering_options = crate::llvm::LoweringOptions {
        auto_parallel,
        native_proofs: proofs,
        ..crate::llvm::LoweringOptions::default()
    };
    let native_ir = || -> Result<String, (u8, String)> {
        let ir = if let Some(gpu) = &auto_gpu {
            crate::llvm::emit_with_gpu_artifacts(
                native,
                lowering_options,
                gpu.native_artifacts(native),
            )
        } else {
            crate::llvm::emit_with_lowering_options(native, lowering_options)
        };
        match cross_target {
            Some(target) => target.retarget(&ir).map_err(problem),
            None => Ok(ir),
        }
    };
    match command {
        "check" => {}
        "ir" => println!("{program:#?}"),
        "proofs" => {
            let lowered = optimized.expect("proofs command runs optimization");
            for certificate in &lowered.abi {
                println!("{certificate}");
            }
            for certificate in &lowered.locals {
                println!("{certificate}");
            }
            println!(
                "{} scalar allocation-elision certificate(s)",
                lowered.locals.len() + lowered.abi.len()
            );
            for certificate in &lowered.ranges {
                println!("{certificate}");
            }
            println!("{} integer range certificate(s)", lowered.ranges.len());
            for certificate in &lowered.guarded_ranges {
                println!("{certificate}");
            }
            println!(
                "{} guarded range certificate(s)",
                lowered.guarded_ranges.len()
            );
        }
        "run" => std::thread::scope(|scope| {
            // The interpreter uses Rust frames for guest calls. Reserve enough
            // stack for useful recursion even in unoptimized builds.
            std::thread::Builder::new()
                .name("vita-interpreter".into())
                .stack_size(stack_size)
                .spawn_scoped(scope, || {
                    let mut input = std::io::stdin().lock();
                    let mut output = std::io::stdout().lock();
                    let mut write = |text: &str| {
                        let _ = output
                            .write_all(text.as_bytes())
                            .and_then(|()| output.flush());
                    };
                    let library = c_library
                        .as_deref()
                        .map(|path| {
                            // The user explicitly selected a trusted Vita C adapter library.
                            unsafe { interpreter::CBufferLibrary::open(path) }.map_err(problem)
                        })
                        .transpose()?;
                    let host =
                        interpreter::CliHost::new(source_path, guest_args).map_err(problem)?;
                    let result = interpreter::execute_with_callbacks(
                        &program,
                        fuel,
                        &mut input,
                        &mut write,
                        library.as_ref(),
                        Some(&host),
                        auto_gpu.as_ref(),
                    );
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
                                error.located(&program).to_string(),
                            ));
                        }
                    }
                    Ok(())
                })
                .map_err(|error| problem(format!("cannot start interpreter: {error}")))?
                .join()
                .map_err(|_| problem("interpreter thread panicked"))?
        })?,
        "emit-llvm" => {
            let llvm = native_ir()?;
            if let Some(output) = output {
                std::fs::write(output, llvm)
                    .map_err(|error| problem(format!("{output}: {error}")))?;
            } else {
                print!("{llvm}");
            }
        }
        "build" => {
            if cross_target.is_none()
                && !cfg!(all(
                    target_arch = "x86_64",
                    target_os = "linux",
                    target_pointer_width = "64"
                ))
            {
                return Err(problem(
                    "native build currently requires an x86_64 Linux host",
                ));
            }
            let llvm = native_ir()?;
            let mut clang = Command::new("clang");
            clang.args([
                "-target",
                cross_target.map_or(crate::llvm::TARGET, CrossTarget::triple),
                "-x",
                "ir",
                "-",
                optimization.level,
            ]);
            if let Some(path) = sysroot {
                if cross_target.is_some_and(CrossTarget::windows) {
                    // The MSVC driver searches LIB and explicit library
                    // directories; its Unix --sysroot option does not find
                    // an extracted Windows SDK.
                    clang.arg(format!("-L{path}"));
                    clang.arg(format!("-L{path}/lib"));
                } else {
                    clang.arg(format!("--sysroot={path}"));
                }
            }
            if let Some(target) = cross_target.filter(|target| target.mac()) {
                clang.arg(match target {
                    CrossTarget::X86Mac => "-mmacosx-version-min=10.15",
                    _ => "-mmacosx-version-min=11.0",
                });
            }
            if let Some(option) = stage {
                clang.arg(option);
            } else if let Some(target) = cross_target {
                clang.arg("-fuse-ld=lld");
                if target.windows() {
                    clang.arg("-rtlib=compiler-rt");
                } else {
                    clang.arg("-lm");
                }
            } else {
                clang.args(["-Wl,--push-state,--as-needed", "-lm", "-Wl,--pop-state"]);
            }
            if stage.is_none() && cross_target.is_none() {
                if auto_gpu.is_some() {
                    clang.arg("-ldl");
                }
                executable_link_options(&mut clang, link_library.as_deref(), runpath)
                    .map_err(problem)?;
            }
            let mut child = clang
                .args(["-o", output.unwrap()])
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|error| problem(format!("cannot start clang: {error}")))?;
            let write_result = child.stdin.take().unwrap().write_all(llvm.as_bytes());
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

pub(crate) fn executable_link_options(
    command: &mut Command,
    library: Option<&Path>,
    runpath: Option<&str>,
) -> Result<(), &'static str> {
    if let Some(library) = library {
        let directory = library.parent().ok_or("missing C library directory")?;
        let name = library.file_name().ok_or("missing C library filename")?;
        // Filename lookup gives the ELF dependency a basename when the DSO
        // has no SONAME. Keep explicitly requested weak callbacks linked.
        let mut lookup = OsString::from("-l:");
        lookup.push(name);
        command
            .arg("-L")
            .arg(directory)
            .arg("-Wl,--push-state,--no-as-needed")
            .arg(lookup)
            .arg("-Wl,--pop-state");
    }
    if let Some(runpath) = runpath {
        command
            .args(["-Wl,--enable-new-dtags", "-Xlinker", "-rpath", "-Xlinker"])
            .arg(runpath);
    }
    Ok(())
}

fn problem(message: impl Into<String>) -> (u8, String) {
    (2, format!("vita: {}", message.into()))
}
