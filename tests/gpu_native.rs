mod redesign_support;

use vita::llvm::gpu_pointwise::{self, Artifact};

#[test]
fn native_gpu_replays_plan_before_emitting_artifact() {
    let source = "$a = [2.0; 65536]; $b = [3.0; 65536]; $out = [0.0; 65536]; $i: usize = 0; * i < a.len() { out[i] = a[i] * b[i] + 1.0; i += 1; } print(out[0]);";
    let program = vita::redesign::check(source).unwrap();
    let (site, mut plan) = gpu_pointwise::candidates(&program)
        .into_iter()
        .next()
        .unwrap();
    plan.output = plan.inputs[0].slot;
    let artifacts = [(
        site,
        Artifact {
            plan,
            amd: false,
            image: vec![0],
        },
    )]
    .into_iter()
    .collect();
    let ir = vita::llvm::emit_with_gpu_artifacts(&program, Default::default(), artifacts);
    assert!(!ir.contains("gpu-pointwise/v1 native"));
    assert!(!ir.contains("@__vita_gpu_dispatch"));
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod hosted {
    use super::*;
    use redesign_support::Scratch;
    use std::path::Path;
    use std::process::{Command, Output};

    const FRESH: &str = "$a = [2.0; 65536]; $b = [3.0; 65536]; $out = [0.0; 65536]; $old = out; $i: usize = 0; $before = i; * i < a.len() { out[i] = a[i] * b[i] + 1.0; i += 1; } print(out[0]); print(out[65535]); print(old[0]); print(before); print(i);";
    const COMPOUND: &str = "$a = [2.0f64; 65536]; $out = [3.0f64; 65536]; $i: usize = 0; * i < a.len() { out[i] += a[i]; i += 1; } print(out[0]); print(i);";
    const SHARED: &str = "fn work(out: f32[], a: f32[], b: f32[]) -> f32[] { $i: usize = 0; * i < a.len() { out[i] = a[i] * b[i] + 1.0; i += 1; } out } $a = [2.0; 65536]; $b = [3.0; 65536]; $out = [0.0; 65536]; $old = out; $changed = work(&out, a, b); print(changed[0]); print(old[0]); print(out[0]);";
    const CAPTURE: &str = "$a = [2.0; 65536]; $factor = 3.0; $out = [0.0; 65536]; $i: usize = 0; * i < a.len() { out[i] = a[i] * factor + 1.0; i += 1; } print(out[0]); print(i);";
    const BOUNDS: &str = "$a = [2.0; 65536]; $b = [3.0; 65535]; $out = [0.0; 65536]; $i: usize = 0; print(17); * i < a.len() { out[i] = a[i] * b[i] + 1.0; i += 1; }";

    fn supported(target: &str, arch: &str) -> bool {
        let triple = if target == "nvidia" {
            "nvptx64-nvidia-cuda"
        } else {
            "amdgcn-amd-amdhsa"
        };
        let Ok(help) = Command::new("llc")
            .args([&format!("-mtriple={triple}"), "-mcpu=help"])
            .output()
        else {
            return false;
        };
        help.status.success()
            && [&help.stdout, &help.stderr].into_iter().any(|bytes| {
                String::from_utf8_lossy(bytes).lines().any(|line| {
                    let mut words = line.split_whitespace();
                    words.next() == Some(arch) && words.next() == Some("-")
                })
            })
            && (target == "nvidia" || Command::new("ld.lld").arg("--version").output().is_ok())
    }

    fn compile(source: &Path, output: &Path, spec: &str, level: &str) {
        let args = [
            "build",
            source.to_str().unwrap(),
            "--experimental-auto-gpu",
            spec,
            level,
            "-o",
            output.to_str().unwrap(),
        ]
        .map(str::to_owned);
        vita::driver::execute_hosted_cli(&args).unwrap();
    }

    fn mock(scratch: &Scratch, binary: &Path, wide: bool, fail: bool) -> Output {
        let mut command = Command::new(binary);
        command
            .env("LD_LIBRARY_PATH", &scratch.0)
            .env("VITA_MOCK_GPU_LAUNCH_LOG", scratch.0.join("launch.log"))
            .env("VITA_MOCK_GPU_CLEANUP_LOG", scratch.0.join("cleanup.log"));
        if wide {
            command
                .env("VITA_MOCK_GPU_F64", "1")
                .env("VITA_MOCK_GPU_ADD", "1");
        }
        if fail {
            command.env("VITA_MOCK_GPU_FAIL_UPLOAD", "1");
        }
        command.output().unwrap()
    }

    fn clear_logs(scratch: &Scratch) {
        for name in ["launch.log", "cleanup.log"] {
            let file = scratch.0.join(name);
            if file.exists() {
                std::fs::remove_file(file).unwrap();
            }
        }
    }

    #[test]
    fn native_gpu_dispatches_embedded_images_and_falls_back_without_committing() {
        let scratch = Scratch::new();
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/gpu_driver.c");
        let library = scratch.0.join("libcuda.so.1");
        assert!(
            Command::new("clang")
                .args(["-shared", "-fPIC", "-o"])
                .arg(&library)
                .arg(fixture)
                .status()
                .unwrap()
                .success()
        );
        std::os::unix::fs::symlink(&library, scratch.0.join("libamdhip64.so.7")).unwrap();
        for (target, arch) in [("nvidia", "sm_80"), ("amd", "gfx1100")] {
            if !supported(target, arch) {
                continue;
            }
            let spec = format!("{target}:{arch}");
            let inspect_source = scratch.0.join("inspect.vita");
            let llvm = scratch.0.join("inspect.ll");
            std::fs::write(&inspect_source, FRESH).unwrap();
            let args = [
                "emit-llvm",
                inspect_source.to_str().unwrap(),
                "--experimental-auto-gpu",
                &spec,
                "-o",
                llvm.to_str().unwrap(),
            ]
            .map(str::to_owned);
            vita::driver::execute_hosted_cli(&args).unwrap();
            let ir = std::fs::read_to_string(&llvm).unwrap();
            assert!(ir.contains("gpu-pointwise/v1 native"));
            assert!(ir.contains("@.vita.gpu.image.0"));
            assert!(
                Command::new("opt")
                    .args(["-passes=verify", "-disable-output"])
                    .arg(&llvm)
                    .status()
                    .unwrap()
                    .success()
            );

            for (name, source, expected, wide, dispatched) in [
                (
                    "fresh",
                    FRESH,
                    "7.00000000e+00\n7.00000000e+00\n0.00000000e+00\n0\n65536\n",
                    false,
                    true,
                ),
                (
                    "compound",
                    COMPOUND,
                    "5.0000000000000000e+00\n65536\n",
                    true,
                    true,
                ),
                (
                    "shared",
                    SHARED,
                    "7.00000000e+00\n7.00000000e+00\n7.00000000e+00\n",
                    false,
                    false,
                ),
                ("capture", CAPTURE, "7.00000000e+00\n65536\n", false, true),
            ] {
                let path = scratch.0.join(format!("{name}.vita"));
                std::fs::write(&path, source).unwrap();
                for level in ["-O0", "-O2"] {
                    let binary = scratch.0.join(format!("{name}-{target}{level}"));
                    compile(&path, &binary, &spec, level);
                    clear_logs(&scratch);
                    let run = mock(&scratch, &binary, wide, false);
                    assert!(
                        run.status.success(),
                        "{}",
                        String::from_utf8_lossy(&run.stderr)
                    );
                    assert_eq!(String::from_utf8(run.stdout).unwrap(), expected);
                    let launched = scratch.0.join("launch.log");
                    if dispatched {
                        assert_eq!(
                            std::fs::read_to_string(launched).unwrap(),
                            format!(
                                "{} 65536\n",
                                if target == "nvidia" { "cuda" } else { "hip" }
                            )
                        );
                        assert_eq!(
                            std::fs::read_to_string(scratch.0.join("cleanup.log")).unwrap(),
                            "0\n"
                        );
                    } else {
                        assert!(!launched.exists());
                    }
                    if name == "fresh" {
                        clear_logs(&scratch);
                        let fallback = mock(&scratch, &binary, wide, true);
                        assert!(fallback.status.success());
                        assert_eq!(String::from_utf8(fallback.stdout).unwrap(), expected);
                        assert!(!scratch.0.join("launch.log").exists());
                        assert_eq!(
                            std::fs::read_to_string(scratch.0.join("cleanup.log")).unwrap(),
                            "0\n"
                        );
                    }
                }
            }
            let source = scratch.0.join("bounds.vita");
            let binary = scratch.0.join("bounds");
            std::fs::write(&source, BOUNDS).unwrap();
            compile(&source, &binary, &spec, "-O2");
            clear_logs(&scratch);
            let run = mock(&scratch, &binary, false, false);
            assert_eq!(run.status.code(), Some(70));
            assert_eq!(run.stdout, b"17\n");
            assert!(String::from_utf8_lossy(&run.stderr).contains("bounds"));
            assert!(!scratch.0.join("launch.log").exists());
        }
    }
}
