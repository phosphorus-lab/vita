mod redesign_support;

use redesign_support::Scratch;
use std::process::Command;
use vita::gpu::{
    Target,
    tensor::{self, Operation, TensorPlan},
};
use vita::ir::Scalar;

#[test]
fn tensor_shapes_and_zero_reductions_are_checked() {
    let plan = TensorPlan::new(
        Operation::Matmul {
            rows: 2,
            inner: 3,
            columns: 4,
        },
        Scalar::Float(32),
    )
    .unwrap();
    assert_eq!(plan.input_elements(), &[6, 12]);
    assert_eq!(plan.output_elements(), 8);
    assert!(
        TensorPlan::new(
            Operation::Matmul {
                rows: usize::MAX,
                inner: 2,
                columns: 1
            },
            Scalar::Float(64)
        )
        .is_err()
    );
    assert!(
        TensorPlan::new(
            Operation::SumRows {
                rows: 2,
                columns: 3
            },
            Scalar::Bool
        )
        .is_err()
    );
    let scratch = Scratch::new();
    let empty = scratch.0.join("empty.bin");
    let output = scratch.0.join("output.bin");
    std::fs::write(&empty, []).unwrap();
    let args = [
        "sum-rows",
        "f32",
        "nvidia",
        "sm_80",
        "3,0",
        output.to_str().unwrap(),
        empty.to_str().unwrap(),
    ]
    .map(str::to_owned);
    #[cfg(all(
        target_os = "linux",
        target_pointer_width = "64",
        target_endian = "little"
    ))]
    {
        tensor::command(&args).unwrap();
        assert_eq!(std::fs::read(&output).unwrap(), vec![0; 12]);
        std::fs::write(&empty, [0; 4]).unwrap();
        assert!(
            tensor::command(&args)
                .unwrap_err()
                .contains("requires 0 bytes")
        );
        assert_eq!(std::fs::read(output).unwrap(), vec![0; 12]);
    }
    #[cfg(not(all(
        target_os = "linux",
        target_pointer_width = "64",
        target_endian = "little"
    )))]
    assert!(tensor::command(&args).is_err());
}

#[test]
fn verifies_tensor_ir_for_both_gpu_targets_and_float_widths() {
    let scratch = Scratch::new();
    let file = scratch.0.join("tensor.ll");
    for target in [Target::Nvidia, Target::Amd] {
        for scalar in [
            Scalar::Float(16),
            Scalar::BFloat16,
            Scalar::Float(32),
            Scalar::Float(64),
        ] {
            for operation in [
                Operation::Matmul {
                    rows: 2,
                    inner: 3,
                    columns: 4,
                },
                Operation::SumRows {
                    rows: 3,
                    columns: 2,
                },
            ] {
                let plan = TensorPlan::new(operation, scalar).unwrap();
                let ir = plan.emit(target);
                assert!(ir.contains("%k = phi i64"));
                assert!(ir.contains("%acc = phi"));
                assert!(ir.contains("icmp ult i64 %index, %count"));
                assert!(ir.contains("%in.shape = icmp ult"));
                assert!(!ir.contains(" fast "));
                if scalar.narrow_float() {
                    assert!(ir.contains("fptrunc double"));
                }
                std::fs::write(&file, ir).unwrap();
                assert!(
                    Command::new("opt")
                        .args(["-passes=verify", "-disable-output"])
                        .arg(&file)
                        .status()
                        .unwrap()
                        .success()
                );
            }
        }
    }
}

// Retarget the identical worker instruction stream to a CPU. Only the thread
// selectors and device calling convention are replaced. This exercises the
// generated index/reduction logic at O0 and O2 without pretending to run on a GPU.
fn emulate(plan: &TensorPlan, harness: &str) {
    let scratch = Scratch::new();
    let ll = scratch.0.join("tensor.ll");
    let c = scratch.0.join("harness.c");
    let ir = plan
        .emit(Target::Nvidia)
        .replace("target triple = \"nvptx64-nvidia-cuda\"", "")
        .replace("ptx_kernel ", "")
        .replace("ptr addrspace(1)", "ptr")
        .replace("llvm.nvvm.read.ptx.sreg.ctaid.x", "test_group")
        .replace("llvm.nvvm.read.ptx.sreg.tid.x", "test_thread")
        .replace("llvm.nvvm.read.ptx.sreg.ntid.x", "test_width");
    std::fs::write(&ll, ir).unwrap();
    std::fs::write(&c, format!("#include <stdint.h>\n#include <assert.h>\nstatic unsigned thread; unsigned test_thread(void) {{ return thread; }} unsigned test_group(void) {{ return 0; }} unsigned test_width(void) {{ return 256; }}\n{harness}")).unwrap();
    for level in ["-O0", "-O2"] {
        let binary = scratch.0.join("verify");
        let build = Command::new("clang")
            .arg(level)
            .arg(&ll)
            .arg(&c)
            .arg("-o")
            .arg(&binary)
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        assert!(Command::new(&binary).status().unwrap().success());
    }
}

#[test]
fn tensor_matmul_order_and_shape_guard_execute_in_generated_worker() {
    let plan = TensorPlan::new(
        Operation::Matmul {
            rows: 2,
            inner: 3,
            columns: 2,
        },
        Scalar::Float(32),
    )
    .unwrap();
    emulate(
        &plan,
        r#"
    void vita_kernel(float*, uint64_t, const float*, const float*);
    int main(void) {
        float a[]={1,2,3,4,5,6}, b[]={7,8,9,10,11,12}, out[]={-1,-1,-1,-1,-1,-1};
        for(thread=0; thread<8; thread++) vita_kernel(out,6,a,b);
        assert(out[0]==58 && out[1]==64 && out[2]==139 && out[3]==154);
        assert(out[4]==-1 && out[5]==-1);
    }"#,
    );
    let plan = TensorPlan::new(
        Operation::SumRows {
            rows: 2,
            columns: 3,
        },
        Scalar::Float(64),
    )
    .unwrap();
    emulate(
        &plan,
        r#"
    void vita_kernel(double*, uint64_t, const double*);
    int main(void) {
        double a[]={1e16,1,-1e16,3,4,5}, out[]={-1,-1,-1};
        for(thread=0; thread<4; thread++) vita_kernel(out,3,a);
        assert(out[0]==0 && out[1]==12 && out[2]==-1);
    }"#,
    );
}

#[test]
fn pointwise_vita_loop_preserves_native_and_interpreted_alias_behavior() {
    redesign_support::assert_output(
        r#"
        $a = [2.0; 17]; $b = [3.0; 17]; $out = [0.0; 17]; $old = out;
        $i: usize = 0; $start = i;
        * i < a.len() { out[i] = a[i] * b[i] + 1.0; i += 1; }
        print(out[0]); print(out[16]); print(old[0]); print(start); print(i);
    "#,
        "7.00000000e+00\n7.00000000e+00\n0.00000000e+00\n0\n17\n",
    );
}
