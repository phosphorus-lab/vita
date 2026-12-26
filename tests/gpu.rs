mod redesign_support;

use redesign_support::{Scratch, assert_output};
use std::process::Command;
use vita::gpu::{self, Target};

const WORKER: &str = "fn affine(a: f32, b: f32) -> f32 { $r = a * b; r += 1.0; r + 0.0 }";

#[test]
fn scalar_kernel_uses_checked_worker_and_bounds_guard() {
    let source = format!("{WORKER}\nprint(affine(3.0, 4.0));");
    assert_output(&source, "1.30000000e+01\n");
    let program = vita::redesign::check(&source).unwrap();
    let scratch = Scratch::new();
    for (target, entry, index) in [
        (
            Target::Nvidia,
            "ptx_kernel",
            "llvm.nvvm.read.ptx.sreg.ctaid.x",
        ),
        (Target::Amd, "amdgpu_kernel", "llvm.amdgcn.workgroup.id.x"),
    ] {
        let ir = gpu::emit(&program, "affine", target).unwrap();
        assert!(ir.contains(&format!("define {entry} void @vita_kernel")));
        assert!(ir.contains(index));
        assert!(ir.contains("icmp ult i64 %index, %count"));
        assert!(ir.find("br i1 %valid").unwrap() < ir.find("load float").unwrap());
        assert!(ir.contains("fmul float"));
        assert!(ir.contains("fadd float"));
        assert!(!ir.contains(" fast "));
        assert!(!ir.contains(" contract "));
        assert!(ir.contains("\"denormal-fp-math\"=\"ieee,ieee\""));
        assert!(ir.contains("\"denormal-fp-math-f32\"=\"ieee,ieee\""));
        let ll = scratch.0.join("kernel.ll");
        std::fs::write(&ll, ir).unwrap();
        assert!(
            Command::new("opt")
                .args(["-passes=verify", "-disable-output"])
                .arg(&ll)
                .status()
                .unwrap()
                .success()
        );
    }
}

#[test]
fn reject_checked_integer_and_observable_effects() {
    for worker in [
        "fn worker(a: i32) -> i32 { a + 1 }",
        "fn worker(a: f32) -> f32 { print(a); a + 1.0 }",
        "fn worker(a: f32) -> f32 { &a = 2.0; a + 1.0 }",
        "fn worker(a: f32[]) -> f32 { a[0] }",
    ] {
        let program = vita::redesign::check(&format!("{worker}\nfn main() {{}} ")).unwrap();
        for target in [Target::Nvidia, Target::Amd] {
            let error = gpu::emit(&program, "worker", target).unwrap_err();
            assert!(error.contains("GPU"));
        }
    }
}

#[cfg(target_os = "linux")]
#[test]
fn native_artifacts_for_installed_llvm_gpu_targets() {
    let Ok(version) = Command::new("llc").arg("--version").output() else {
        return;
    };
    let targets = String::from_utf8_lossy(&version.stdout);
    let scratch = Scratch::new();
    let source = scratch.0.join("worker.vita");
    std::fs::write(&source, WORKER).unwrap();
    for (target, arch, extension) in [("nvidia", "sm_80", "ptx"), ("amd", "gfx1100", "hsaco")] {
        if target == "nvidia" && !targets.contains("nvptx64")
            || target == "amd"
                && (!targets.contains("amdgcn")
                    || Command::new("ld.lld").arg("--version").output().is_err())
        {
            continue;
        }
        let output = scratch.0.join(format!("kernel.{extension}"));
        let args = [
            source.to_str().unwrap(),
            "affine",
            target,
            arch,
            output.to_str().unwrap(),
        ]
        .map(str::to_owned);
        gpu::command(&args).unwrap();
        let bytes = std::fs::read(&output).unwrap();
        if target == "nvidia" {
            let ptx = String::from_utf8(bytes).unwrap();
            assert!(ptx.contains(".target sm_80"));
            assert!(ptx.contains(".entry vita_kernel"));
            assert!(ptx.contains("mul.rn.f32") && ptx.contains("add.rn.f32"));
            assert!(!ptx.contains("fma.") && !ptx.contains(".ftz"));
        } else {
            assert_eq!(&bytes[..4], b"\x7fELF");
            assert_eq!(&bytes[16..20], &[3, 0, 224, 0]); // ET_DYN, EM_AMDGPU
            let source_ir = scratch.0.join("device.ll");
            let assembly = scratch.0.join("device.s");
            let mut emit_args = args.clone().to_vec();
            emit_args[4] = source_ir.to_str().unwrap().to_owned();
            emit_args.push("--emit-llvm".into());
            gpu::command(&emit_args).unwrap();
            assert!(
                Command::new("llc")
                    .args([
                        "-O2",
                        "-fp-contract=off",
                        "-mcpu=gfx1100",
                        "-filetype=asm",
                        "-o"
                    ])
                    .arg(&assembly)
                    .arg(&source_ir)
                    .status()
                    .unwrap()
                    .success()
            );
            let text = std::fs::read_to_string(assembly).unwrap();
            assert!(text.contains("v_mul_f32") && text.contains("v_add_f32"));
            assert!(!text.contains("v_fma_f32") && !text.contains("v_fmac_f32"));
            // AMD's mode 3 keeps denormal inputs and results, mode 0 rounds to nearest.
            assert!(text.lines().any(
                |line| line.trim().starts_with(".amdhsa_float_denorm_mode_32")
                    && line.split_whitespace().nth(1) == Some("3")
            ));
            assert!(text.lines().any(
                |line| line.trim().starts_with(".amdhsa_float_round_mode_32")
                    && line.split_whitespace().nth(1) == Some("0")
            ));

            assert!(
                bytes
                    .windows(b"vita_kernel.kd".len())
                    .any(|bytes| bytes == b"vita_kernel.kd")
            );
        }
        let mut bad = args;
        bad[3] = if target == "nvidia" {
            "sm_invalid"
        } else {
            "gfxinvalid"
        }
        .into();
        assert!(
            gpu::command(&bad)
                .unwrap_err()
                .contains("does not support GPU architecture")
        );
    }
}

#[test]
fn declaration_module_selects_its_own_worker_after_imports() {
    let scratch = Scratch::new();
    let source = scratch.0.join("worker.vita");
    std::fs::write(
        scratch.0.join("other.vita"),
        "@fn worker(x: f64) -> f64 { x * 2.0 }",
    )
    .unwrap();
    std::fs::write(
        &source,
        "#other; fn worker(x: f64, y: f64) -> f64 { -x / y }",
    )
    .unwrap();
    let output = scratch.0.join("worker.ll");
    let args = [
        source.to_str().unwrap(),
        "worker",
        "amd",
        "gfx1100",
        output.to_str().unwrap(),
        "--emit-llvm",
    ]
    .map(str::to_owned);
    gpu::command(&args).unwrap();
    let ir = std::fs::read_to_string(&output).unwrap();
    assert!(ir.contains("fneg double"));
    assert!(ir.contains("fdiv double"));
    assert!(!ir.contains("fmul double"));
    let mut overwrite = args;
    overwrite[4] = source.to_str().unwrap().to_owned();
    assert!(
        gpu::command(&overwrite)
            .unwrap_err()
            .contains("refusing to overwrite")
    );
}

#[cfg(all(
    target_os = "linux",
    target_pointer_width = "64",
    target_endian = "little"
))]
#[test]
fn launcher_validates_input_count_and_width_before_loading_driver() {
    let scratch = Scratch::new();
    let source = scratch.0.join("worker.vita");
    let output = scratch.0.join("result.bin");
    let left = scratch.0.join("left.bin");
    let right = scratch.0.join("right.bin");
    std::fs::write(&source, WORKER).unwrap();
    std::fs::write(&left, [1, 2, 3]).unwrap();
    std::fs::write(&right, [0; 4]).unwrap();
    let args = [
        source.to_str().unwrap(),
        "affine",
        "nvidia",
        "sm_80",
        output.to_str().unwrap(),
        left.to_str().unwrap(),
        right.to_str().unwrap(),
    ]
    .map(str::to_owned);
    assert!(
        gpu::run_command(&args[..6])
            .unwrap_err()
            .contains("requires 2 input")
    );
    assert!(
        gpu::run_command(&args)
            .unwrap_err()
            .contains("multiple of 4")
    );
    std::fs::write(&left, [0; 8]).unwrap();
    assert!(
        gpu::run_command(&args)
            .unwrap_err()
            .contains("same element count")
    );
    assert!(!output.exists());
    std::fs::write(&left, []).unwrap();
    std::fs::write(&right, []).unwrap();
    gpu::run_command(&args).unwrap();
    assert!(std::fs::read(&output).unwrap().is_empty());
    let mut overwrite = args;
    overwrite[4] = left.to_str().unwrap().to_owned();
    assert!(
        gpu::run_command(&overwrite)
            .unwrap_err()
            .contains("refusing to overwrite an input")
    );
}
