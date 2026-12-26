//! Explicit, independent elementwise kernels for device-resident float buffers.
//!
//! Reuse the checked scalar ABI and local promotion before accepting a limited
//! set of operations with no host runtime or observable cell identity.
use crate::ir::{Binary, Expression, ExpressionKind, Function, Program, Scalar, Statement, Type};
use std::fmt::Write;
use std::path::Path;
pub(crate) mod auto;
#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    target_endian = "little"
))]
mod runtime;
pub mod tensor;
pub(crate) use auto::AutoGpu;
#[cfg(target_os = "linux")]
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Nvidia,
    Amd,
}

impl Target {
    fn triple(self) -> &'static str {
        match self {
            Self::Nvidia => "nvptx64-nvidia-cuda",
            Self::Amd => "amdgcn-amd-amdhsa",
        }
    }
}

fn scalar_type(ty: &Type) -> Result<&'static str, String> {
    match ty {
        Type::Scalar(Scalar::Float(16)) => Ok("half"),
        Type::Scalar(Scalar::BFloat16) => Ok("bfloat"),
        Type::Scalar(Scalar::Float(32)) => Ok("float"),
        Type::Scalar(Scalar::Float(64)) => Ok("double"),
        _ => Err(format!(
            "GPU kernels support only independent f16/bf16/f32/f64 values, found {ty}"
        )),
    }
}

struct Kernel<'a> {
    function: &'a Function,
    ir: String,
    next: usize,
    locals: Vec<Option<String>>,
}

impl Kernel<'_> {
    fn value(&mut self, instruction: &str) -> String {
        let name = format!("%v{}", self.next);
        self.next += 1;
        writeln!(self.ir, "  {name} = {instruction}").unwrap();
        name
    }

    fn expression(&mut self, expression: &Expression) -> Result<String, String> {
        let ty = scalar_type(&expression.ty)?;
        let value = match &expression.kind {
            ExpressionKind::Local(local) => self.locals[*local]
                .clone()
                .ok_or_else(|| "GPU read of uninitialized local".to_string())?,
            ExpressionKind::Integer(bits) => {
                let width = expression.ty.scalar().expect("checked GPU scalar").bits();
                self.value(&format!("bitcast i{width} {bits} to {ty}"))
            }
            ExpressionKind::CheckedNegate(value) => {
                let value = self.expression(value)?;
                self.value(&format!("fneg {ty} {value}"))
            }
            ExpressionKind::CheckedBinary {
                operation,
                left,
                right,
            } => {
                let op = match operation {
                    Binary::Add => "fadd",
                    Binary::Subtract => "fsub",
                    Binary::Multiply => "fmul",
                    Binary::Divide => "fdiv",
                    _ => return Err(format!("GPU unsupported floating operation {operation:?}")),
                };
                let left = self.expression(left)?;
                let right = self.expression(right)?;
                if expression
                    .ty
                    .scalar()
                    .expect("checked GPU scalar")
                    .narrow_float()
                {
                    // Match the native checked ABI: round each narrow operation
                    // after evaluating it in binary64.
                    let left = self.value(&format!("fpext {ty} {left} to double"));
                    let right = self.value(&format!("fpext {ty} {right} to double"));
                    let wide = self.value(&format!("{op} double {left}, {right}"));
                    self.value(&format!("fptrunc double {wide} to {ty}"))
                } else {
                    self.value(&format!("{op} {ty} {left}, {right}"))
                }
            }
            _ => {
                return Err(format!(
                    "GPU unsupported expression at {:?}: {:?}",
                    expression.span, expression.kind
                ));
            }
        };
        Ok(value)
    }

    fn body(&mut self) -> Result<(), String> {
        // The checked ABI removes cell identity only where its verifier proves
        // it unobservable. Reject any remaining cells, effects or control flow.
        for local in &self.function.locals {
            if local.drop.is_some() {
                return Err("GPU local has a destructor".into());
            }
            scalar_type(&local.ty)?;
        }
        for (index, &local) in self.function.parameters.iter().enumerate() {
            let ty = scalar_type(&self.function.locals[local].ty)?;
            let address = self.value(&format!(
                "getelementptr {ty}, ptr addrspace(1) %input{index}, i64 %index"
            ));
            let value = self.value(&format!("load {ty}, ptr addrspace(1) {address}"));
            self.locals[local] = Some(value);
        }
        let ty = scalar_type(&self.function.result)?;
        for (index, statement) in self.function.body.statements.iter().enumerate() {
            match statement {
                Statement::Initialize { local, value } | Statement::Assign { local, value } => {
                    let value = self.expression(value)?;
                    scalar_type(&self.function.locals[*local].ty)?;
                    self.locals[*local] = Some(value);
                }
                Statement::Return(value) if index + 1 == self.function.body.statements.len() => {
                    let value = self.expression(value)?;
                    let address = self.value(&format!(
                        "getelementptr {ty}, ptr addrspace(1) %output, i64 %index"
                    ));
                    writeln!(
                        self.ir,
                        "  store {ty} {value}, ptr addrspace(1) {address}\n  br label %exit"
                    )
                    .unwrap();
                    return Ok(());
                }
                _ => return Err(format!("GPU unsupported statement: {statement:?}")),
            }
        }
        Err("GPU kernel requires a scalar return".into())
    }
}

/// Emit a device entry named `vita_kernel`. Each invocation transforms one
/// element from each input buffer into one element in the output buffer.
/// The caller supplies device buffers of `count` elements and a 1D launch.
pub fn emit(program: &Program, name: &str, target: Target) -> Result<String, String> {
    Ok(emit_kernel(program, name, target)?.ir)
}

struct KernelCode {
    ir: String,
    /// Byte widths of the scalar device buffers in source parameter order.
    #[cfg_attr(
        not(all(
            target_os = "linux",
            target_pointer_width = "64",
            target_endian = "little"
        )),
        allow(dead_code)
    )]
    input_widths: Vec<usize>,
    #[cfg_attr(
        not(all(
            target_os = "linux",
            target_pointer_width = "64",
            target_endian = "little"
        )),
        allow(dead_code)
    )]
    output_width: usize,
}

fn emit_kernel(program: &Program, name: &str, target: Target) -> Result<KernelCode, String> {
    // Library compilation assigns a namespace after loading the imports. Each
    // loaded module contributes one source file; the root gets the last ID.
    let root_symbol = format!("#m{}.{name}", program.source_files.len().saturating_sub(1));
    let source = program
        .functions
        .iter()
        .position(|function| function.name == name || function.name == root_symbol)
        .ok_or_else(|| format!("GPU kernel function '{name}' not found in the source file"))?;
    if source == program.entry || program.functions[source].receiver {
        return Err("GPU kernel must be a standalone ordinary function".into());
    }
    let (lowered, proofs) = crate::scalar_abi::optimize(program);
    let id = proofs
        .iter()
        .find(|proof| proof.source == source)
        .map_or(source, |proof| proof.variant);
    let (lowered, _) = crate::scalar_locals::optimize(&lowered);
    emit_worker(&lowered.functions[id], target)
}

fn emit_worker(function: &Function, target: Target) -> Result<KernelCode, String> {
    if function.parameters.is_empty() {
        return Err("GPU kernel requires at least one input buffer".into());
    }
    let mut kernel = Kernel {
        function,
        ir: String::new(),
        next: 0,
        locals: vec![None; function.locals.len()],
    };
    kernel.ir = device_header(target, function.parameters.len());
    kernel.body()?;
    device_footer(&mut kernel.ir, target);
    let width = |ty: &Type| match ty {
        Type::Scalar(scalar) if scalar.floating() => (scalar.bits() / 8) as usize,
        _ => unreachable!("checked GPU float buffer signature"),
    };
    Ok(KernelCode {
        ir: kernel.ir,
        input_widths: function
            .parameters
            .iter()
            .map(|&id| width(&function.locals[id].ty))
            .collect(),
        output_width: width(&function.result),
    })
}

fn device_header(target: Target, input_count: usize) -> String {
    let mut ir = String::new();
    writeln!(ir, "target triple = \"{}\"\n", target.triple()).unwrap();
    let (convention, group, thread, block_size, attrs) = match target {
        Target::Nvidia => {
            ir.push_str("declare i32 @llvm.nvvm.read.ptx.sreg.ctaid.x()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.tid.x()\ndeclare i32 @llvm.nvvm.read.ptx.sreg.ntid.x()\n");
            (
                "ptx_kernel",
                "llvm.nvvm.read.ptx.sreg.ctaid.x",
                "llvm.nvvm.read.ptx.sreg.tid.x",
                "%width",
                " #0",
            )
        }
        Target::Amd => {
            ir.push_str("declare i32 @llvm.amdgcn.workgroup.id.x()\ndeclare i32 @llvm.amdgcn.workitem.id.x()\n");
            (
                "amdgpu_kernel",
                "llvm.amdgcn.workgroup.id.x",
                "llvm.amdgcn.workitem.id.x",
                "256",
                " #0 !reqd_work_group_size !0",
            )
        }
    };
    write!(
        ir,
        "\ndefine {convention} void @vita_kernel(ptr addrspace(1) %output, i64 %count"
    )
    .unwrap();
    for index in 0..input_count {
        write!(ir, ", ptr addrspace(1) %input{index}").unwrap();
    }
    writeln!(ir, "){attrs} {{\nentry:\n  %group32 = call i32 @{group}()\n  %thread32 = call i32 @{thread}()\n  %group = zext i32 %group32 to i64\n  %thread = zext i32 %thread32 to i64").unwrap();
    if target == Target::Nvidia {
        ir.push_str("  %width32 = call i32 @llvm.nvvm.read.ptx.sreg.ntid.x()\n  %width = zext i32 %width32 to i64\n");
    }
    writeln!(ir, "  %base = mul i64 %group, {block_size}\n  %index = add i64 %base, %thread\n  %valid = icmp ult i64 %index, %count\n  br i1 %valid, label %body, label %exit\nbody:").unwrap();
    ir
}

fn device_footer(ir: &mut String, target: Target) {
    ir.push_str("exit:\n  ret void\n}\n");
    ir.push_str("\nattributes #0 = { \"denormal-fp-math\"=\"ieee,ieee\" \"denormal-fp-math-f32\"=\"ieee,ieee\"");
    if target == Target::Amd {
        ir.push_str(
            " \"amdgpu-flat-work-group-size\"=\"256,256\" }\n!0 = !{i32 256, i32 1, i32 1}\n",
        );
    } else {
        ir.push_str(" }\n");
    }
}

/// Compile a declarations-only Vita module into a PTX or HSA code object.
pub fn command(args: &[String]) -> Result<(), String> {
    let [source, name, target, arch, output, rest @ ..] = args else {
        return Err(
            "usage: vitac gpu <file> <function> <nvidia|amd> <architecture> <output> [--emit-llvm]"
                .into(),
        );
    };
    let target = parse_target(target, arch)?;
    let llvm_only = match rest {
        [] => false,
        [option] if option == "--emit-llvm" => true,
        _ => return Err("expected optional --emit-llvm".into()),
    };
    let code = compile_source(Path::new(source), name, target, Path::new(output))?;
    if llvm_only {
        return std::fs::write(output, code.ir).map_err(|error| error.to_string());
    }
    compile_device(&code.ir, target, arch, Path::new(output))
}

fn parse_target(target: &str, arch: &str) -> Result<Target, String> {
    let target = match target {
        "nvidia" => Target::Nvidia,
        "amd" => Target::Amd,
        _ => return Err("GPU target must be nvidia or amd".into()),
    };
    let arch_prefix = if target == Target::Nvidia {
        "sm_"
    } else {
        "gfx"
    };
    if !arch.starts_with(arch_prefix)
        || !arch[arch_prefix.len()..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric())
        || arch.len() == arch_prefix.len()
    {
        return Err(format!("GPU architecture must begin with {arch_prefix}"));
    }
    Ok(target)
}

fn compile_source(
    path: &Path,
    name: &str,
    target: Target,
    destination: &Path,
) -> Result<KernelCode, String> {
    let source_file = path.canonicalize().map_err(|error| error.to_string())?;
    if destination
        .canonicalize()
        .is_ok_and(|file| file == source_file)
    {
        return Err("refusing to overwrite the source file".into());
    }
    let contents = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let program = crate::redesign_prepare::compile_path(path, &contents, Some(destination), true)
        .map_err(|error| error.to_string())?;
    emit_kernel(&program, name, target)
}

/// Compile and run a checked GPU worker on the first device. Each input file
/// contains consecutive little-endian IEEE float values of its parameter type.
#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    target_endian = "little"
))]
pub fn run_command(args: &[String]) -> Result<(), String> {
    let [source, name, target, arch, output, input_paths @ ..] = args else {
        return Err("usage: vitac gpu-run <file> <function> <nvidia|amd> <architecture> <output.bin> <input.bin>...".into());
    };
    let target = parse_target(target, arch)?;
    let output = Path::new(output);
    let code = compile_source(Path::new(source), name, target, output)?;
    if input_paths.len() != code.input_widths.len() {
        return Err(format!(
            "GPU function requires {} input files; received {}",
            code.input_widths.len(),
            input_paths.len()
        ));
    }
    let output_file = output.canonicalize().ok();
    let mut input = Vec::new();
    let mut count = None;
    for (index, (path, width)) in input_paths.iter().zip(&code.input_widths).enumerate() {
        let file = Path::new(path)
            .canonicalize()
            .map_err(|error| format!("{path}: {error}"))?;
        if output_file.as_ref() == Some(&file) {
            return Err("refusing to overwrite an input file".into());
        }
        let bytes = std::fs::read(file).map_err(|error| format!("{path}: {error}"))?;
        if bytes.len() % width != 0 {
            return Err(format!(
                "GPU input {index} byte length must be a multiple of {width}"
            ));
        }
        let elements = bytes.len() / width;
        if count.is_some_and(|count| count != elements) {
            return Err("GPU inputs must have the same element count".into());
        }
        count = Some(elements);
        input.push(bytes);
    }
    // The checked compiler requires at least one argument. The launcher uses
    // a fixed 256-wide block and the grid dimension is 32-bit on both drivers.
    let count = count.expect("nonempty checked GPU signature");
    let mut result = output_bytes(count, code.output_width)?;
    if count != 0 {
        launch_ir(target, arch, &code.ir, &input, count, &mut result)?;
    }
    publish_output(output, &result)
}

#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    target_endian = "little"
))]
fn output_bytes(count: usize, width: usize) -> Result<Vec<u8>, String> {
    let size = count
        .checked_mul(width)
        .ok_or_else(|| "GPU output byte length overflows".to_string())?;
    let mut result = Vec::new();
    result
        .try_reserve_exact(size)
        .map_err(|error| format!("cannot allocate GPU result: {error}"))?;
    result.resize(size, 0);
    Ok(result)
}

#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    target_endian = "little"
))]
fn launch_ir(
    target: Target,
    arch: &str,
    ir: &str,
    input: &[Vec<u8>],
    count: usize,
    result: &mut [u8],
) -> Result<(), String> {
    let temp = crate::incremental::TempDir::new(&std::env::temp_dir())?;
    let artifact = temp.0.join(if target == Target::Nvidia {
        "kernel.ptx"
    } else {
        "kernel.hsaco"
    });
    compile_device(ir, target, arch, &artifact)?;
    launch_artifact(target, &artifact, input, count, result)
}

#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    target_endian = "little"
))]
fn launch_artifact(
    target: Target,
    artifact: &Path,
    input: &[Vec<u8>],
    count: usize,
    result: &mut [u8],
) -> Result<(), String> {
    let blocks = u32::try_from(count.div_ceil(256))
        .map_err(|_| "GPU launch exceeds 32-bit grid size".to_string())?;
    runtime::launch(target, artifact, input, count as u64, blocks, result)
}

#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    target_endian = "little"
))]
fn publish_output(output: &Path, result: &[u8]) -> Result<(), String> {
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = crate::incremental::TempDir::new(parent)?;
    let result_path = temp.0.join("result.bin");
    std::fs::write(&result_path, result).map_err(|error| error.to_string())?;
    std::fs::rename(&result_path, output).map_err(|error| error.to_string())
}

#[cfg(not(all(
    target_os = "linux",
    target_pointer_width = "64",
    target_endian = "little"
)))]
pub fn run_command(_: &[String]) -> Result<(), String> {
    Err("GPU launcher requires a 64-bit little-endian Linux host".into())
}

#[cfg(target_os = "linux")]
fn compile_device(ir: &str, target: Target, arch: &str, output: &Path) -> Result<(), String> {
    // LLVM silently uses a default target for some unknown CPU names. Reject
    // these before code generation to avoid a mislabeled device artifact.
    let available = Command::new("llc")
        .args([&format!("-mtriple={}", target.triple()), "-mcpu=help"])
        .output()
        .map_err(|error| format!("cannot run LLVM llc: {error}"))?;
    if !available.status.success() {
        return Err(format!(
            "LLVM GPU backend unavailable: {}",
            String::from_utf8_lossy(&available.stderr)
        ));
    }
    let recognized = [&available.stdout, &available.stderr]
        .into_iter()
        .any(|bytes| {
            String::from_utf8_lossy(bytes).lines().any(|line| {
                let mut words = line.split_whitespace();
                words.next() == Some(arch) && words.next() == Some("-")
            })
        });
    if !recognized {
        return Err(format!("LLVM does not support GPU architecture {arch}"));
    }
    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let temp = crate::incremental::TempDir::new(parent)?;
    let input = temp.0.join("kernel.ll");
    let object = temp.0.join("kernel.o");
    let code = temp.0.join("kernel.code");
    std::fs::write(&input, ir).map_err(|error| error.to_string())?;
    let destination = if target == Target::Amd {
        &object
    } else {
        &code
    };
    let status = Command::new("llc")
        .args([
            "-O2",
            "-fp-contract=off",
            &format!("-mcpu={arch}"),
            if target == Target::Amd {
                "-filetype=obj"
            } else {
                "-filetype=asm"
            },
            "-o",
        ])
        .arg(destination)
        .arg(&input)
        .status()
        .map_err(|error| format!("cannot run LLVM llc: {error}"))?;
    if !status.success() {
        return Err(format!("LLVM GPU compilation failed: {status}"));
    }
    if target == Target::Amd {
        let status = Command::new("ld.lld")
            .args(["-shared", "--no-undefined", "-o"])
            .arg(&code)
            .arg(&object)
            .status()
            .map_err(|error| format!("cannot run LLVM ld.lld: {error}"))?;
        if !status.success() {
            return Err(format!("AMDGPU code object link failed: {status}"));
        }
    }
    std::fs::rename(&code, output).map_err(|error| error.to_string())
}

#[cfg(not(target_os = "linux"))]
fn compile_device(_: &str, _: Target, _: &str, _: &Path) -> Result<(), String> {
    Err(
        "native GPU object emission currently requires a Linux host; --emit-llvm is portable"
            .into(),
    )
}
