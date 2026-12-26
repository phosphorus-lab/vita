//! Row-major tensor kernels. Each output element owns its ordered reduction.
//! Shapes are checked on the host before constructing either a kernel or its
//! buffer ABI; no runtime multiplication of untrusted extents is needed.
use super::{Target, device_footer, device_header, parse_target, scalar_type};
use crate::ir::{Scalar, Type};
use std::fmt::Write;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Matmul {
        rows: usize,
        inner: usize,
        columns: usize,
    },
    SumRows {
        rows: usize,
        columns: usize,
    },
}

pub struct TensorPlan {
    operation: Operation,
    scalar: Scalar,
    inputs: Vec<usize>,
    output: usize,
}

impl TensorPlan {
    pub fn new(operation: Operation, scalar: Scalar) -> Result<Self, String> {
        scalar_type(&Type::Scalar(scalar))?;
        let product = |a: usize, b: usize| {
            a.checked_mul(b)
                .ok_or_else(|| "GPU tensor shape overflows element count".to_string())
        };
        let (inputs, output) = match operation {
            Operation::Matmul {
                rows,
                inner,
                columns,
            } => (
                vec![product(rows, inner)?, product(inner, columns)?],
                product(rows, columns)?,
            ),
            Operation::SumRows { rows, columns } => (vec![product(rows, columns)?], rows),
        };
        let width = (scalar.bits() / 8) as usize;
        if inputs.iter().chain(std::iter::once(&output)).any(|&count| {
            count
                .checked_mul(width)
                .is_none_or(|size| size > isize::MAX as usize)
        }) {
            return Err("GPU tensor shape overflows buffer byte size".into());
        }
        Ok(Self {
            operation,
            scalar,
            inputs,
            output,
        })
    }

    pub fn input_elements(&self) -> &[usize] {
        &self.inputs
    }
    pub fn output_elements(&self) -> usize {
        self.output
    }

    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        target_endian = "little"
    ))]
    fn width(&self) -> usize {
        (self.scalar.bits() / 8) as usize
    }

    fn reduction_length(&self) -> usize {
        match self.operation {
            Operation::Matmul { inner, .. } => inner,
            Operation::SumRows { columns, .. } => columns,
        }
    }

    pub fn emit(&self, target: Target) -> String {
        let ty = scalar_type(&Type::Scalar(self.scalar)).expect("checked GPU scalar");
        let mut ir = device_header(target, self.inputs.len());
        // The artifact's shape is fixed. A larger launch count must never
        // access past its output extent, even when called by an external host.
        writeln!(ir, "  %in.shape = icmp ult i64 %index, {}\n  br i1 %in.shape, label %reduce.init, label %exit\nreduce.init:", self.output).unwrap();
        if self.output == 0 {
            ir.push_str("  br label %exit\n");
            device_footer(&mut ir, target);
            return ir;
        }
        match self.operation {
            Operation::Matmul { inner, columns, .. } => {
                writeln!(ir, "  %row = udiv i64 %index, {columns}\n  %col = urem i64 %index, {columns}\n  %row.base = mul i64 %row, {inner}").unwrap();
            }
            Operation::SumRows { columns, .. } => {
                writeln!(ir, "  %row.base = mul i64 %index, {columns}").unwrap();
            }
        }
        writeln!(ir, "  br label %reduce\nreduce:\n  %k = phi i64 [0, %reduce.init], [%k.next, %reduce.step]\n  %acc = phi {ty} [0.0, %reduce.init], [%sum, %reduce.step]\n  %more = icmp ult i64 %k, {}\n  br i1 %more, label %reduce.step, label %reduce.done\nreduce.step:\n  %left.index = add i64 %row.base, %k\n  %left.addr = getelementptr {ty}, ptr addrspace(1) %input0, i64 %left.index\n  %left = load {ty}, ptr addrspace(1) %left.addr", self.reduction_length()).unwrap();
        let value = match self.operation {
            Operation::Matmul { columns, .. } => {
                writeln!(ir, "  %right.row = mul i64 %k, {columns}\n  %right.index = add i64 %right.row, %col\n  %right.addr = getelementptr {ty}, ptr addrspace(1) %input1, i64 %right.index\n  %right = load {ty}, ptr addrspace(1) %right.addr").unwrap();
                self.arithmetic(&mut ir, ty, "product", "fmul", "%left", "%right");
                "%product"
            }
            Operation::SumRows { .. } => "%left",
        };
        self.arithmetic(&mut ir, ty, "sum", "fadd", "%acc", value);
        writeln!(ir, "  %k.next = add i64 %k, 1\n  br label %reduce\nreduce.done:\n  %out.addr = getelementptr {ty}, ptr addrspace(1) %output, i64 %index\n  store {ty} %acc, ptr addrspace(1) %out.addr\n  br label %exit").unwrap();
        device_footer(&mut ir, target);
        ir
    }

    fn arithmetic(&self, ir: &mut String, ty: &str, name: &str, op: &str, left: &str, right: &str) {
        if self.scalar.narrow_float() {
            writeln!(ir, "  %{name}.left = fpext {ty} {left} to double\n  %{name}.right = fpext {ty} {right} to double\n  %{name}.wide = {op} double %{name}.left, %{name}.right\n  %{name} = fptrunc double %{name}.wide to {ty}").unwrap();
        } else {
            writeln!(ir, "  %{name} = {op} {ty} {left}, {right}").unwrap();
        }
    }
}

fn parse(operation: &str, scalar: &str, shape: &str) -> Result<TensorPlan, String> {
    let scalar = match scalar {
        "f16" => Scalar::Float(16),
        "bf16" => Scalar::BFloat16,
        "f32" => Scalar::Float(32),
        "f64" => Scalar::Float(64),
        _ => return Err("GPU tensor scalar must be f16, bf16, f32, or f64".into()),
    };
    let shape = shape
        .split(',')
        .map(|dim| {
            dim.parse::<usize>()
                .map_err(|_| format!("invalid GPU tensor extent {dim}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let operation =
        match (operation, shape.as_slice()) {
            ("matmul", &[rows, inner, columns]) => Operation::Matmul {
                rows,
                inner,
                columns,
            },
            ("sum-rows", &[rows, columns]) => Operation::SumRows { rows, columns },
            _ => return Err(
                "GPU tensor expects matmul with shape m,k,n or sum-rows with shape rows,columns"
                    .into(),
            ),
        };
    TensorPlan::new(operation, scalar)
}

/// Produce a shaped device artifact or execute it with raw float buffers.
pub fn command(args: &[String]) -> Result<(), String> {
    let [
        operation,
        scalar,
        target,
        architecture,
        shape,
        output,
        rest @ ..,
    ] = args
    else {
        return Err("usage: vitac gpu-tensor <matmul|sum-rows> <f16|bf16|f32|f64> <nvidia|amd> <arch> <shape> <output> [--emit-llvm|--emit-device|<input.bin>...]".into());
    };
    let plan = parse(operation, scalar, shape)?;
    let target = parse_target(target, architecture)?;
    let output_path = Path::new(output);
    match rest {
        [flag] if flag == "--emit-llvm" => {
            std::fs::write(output_path, plan.emit(target)).map_err(|error| error.to_string())
        }
        [flag] if flag == "--emit-device" => {
            super::compile_device(&plan.emit(target), target, architecture, output_path)
        }
        _ => run(&plan, target, architecture, output_path, rest),
    }
}

#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    target_endian = "little"
))]
fn run(
    plan: &TensorPlan,
    target: Target,
    architecture: &str,
    output: &Path,
    paths: &[String],
) -> Result<(), String> {
    if paths.len() != plan.inputs.len() {
        return Err(format!(
            "GPU tensor requires {} input files; received {}",
            plan.inputs.len(),
            paths.len()
        ));
    }
    let output_file = output.canonicalize().ok();
    let mut input = Vec::with_capacity(paths.len());
    for (path, &count) in paths.iter().zip(&plan.inputs) {
        let file = Path::new(path)
            .canonicalize()
            .map_err(|error| format!("{path}: {error}"))?;
        if output_file.as_ref() == Some(&file) {
            return Err("refusing to overwrite an input file".into());
        }
        let bytes = std::fs::read(file).map_err(|error| format!("{path}: {error}"))?;
        if bytes.len() != count * plan.width() {
            return Err(format!(
                "GPU tensor input {path} requires {} bytes; received {}",
                count * plan.width(),
                bytes.len()
            ));
        }
        input.push(bytes);
    }
    let mut result = super::output_bytes(plan.output, plan.width())?;
    if plan.output != 0 && plan.reduction_length() != 0 {
        super::launch_ir(
            target,
            architecture,
            &plan.emit(target),
            &input,
            plan.output,
            &mut result,
        )?;
    }
    super::publish_output(output, &result)
}

#[cfg(not(all(
    target_os = "linux",
    target_pointer_width = "64",
    target_endian = "little"
)))]
fn run(_: &TensorPlan, _: Target, _: &str, _: &Path, _: &[String]) -> Result<(), String> {
    Err("GPU tensor launcher requires a 64-bit little-endian Linux host".into())
}
