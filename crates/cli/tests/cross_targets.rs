use std::{fs, process::Command};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

#[test]
fn cross_targets_emit_the_requested_object_formats() {
    let scratch = Scratch::new();
    let source = scratch.0.join("main.vita");
    fs::write(&source, r#"fn main() { $a = [1, 2]; $b = a; b[0] += 4; print("hello"); print(a[0]); print(b[0]); print(f32::from(1.5f16).exp()); print(f32::from(1.5bf16).cos()); }"#).unwrap();
    for (target, format) in [
        ("aarch64-unknown-linux-gnu", "elf64-littleaarch64"),
        ("x86_64-pc-windows-msvc", "COFF-x86-64"),
        ("aarch64-pc-windows-msvc", "COFF-ARM64"),
        ("aarch64-apple-darwin", "Mach-O arm64"),
        ("x86_64-apple-darwin", "Mach-O 64-bit x86-64"),
    ] {
        let object = scratch.0.join(format!("{target}.o"));
        let result = Command::new(env!("CARGO_BIN_EXE_vitac"))
            .args(["--target", target, "-c", "-O2"])
            .arg(&source)
            .arg("-o")
            .arg(&object)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{target}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let inspection = Command::new("llvm-readobj")
            .arg("--file-headers")
            .arg(&object)
            .output()
            .unwrap();
        assert!(inspection.status.success());
        let headers = String::from_utf8_lossy(&inspection.stdout);
        assert!(
            headers.to_lowercase().contains(&format.to_lowercase()),
            "{target}: {headers}"
        );
    }
}

#[test]
fn cross_targets_reject_unported_host_operations_before_emission() {
    let scratch = Scratch::new();
    let source = scratch.0.join("main.vita");
    fs::write(&source, "#stdlib::file; fn main() { print(file::cwd()); }").unwrap();
    let object = scratch.0.join("main.o");
    let result = Command::new(env!("CARGO_BIN_EXE_vitac"))
        .args(["--target=aarch64-apple-darwin", "-c"])
        .arg(&source)
        .arg("-o")
        .arg(&object)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("portable target"));
    assert!(!object.exists());
}

#[test]
fn aarch64_code_executes_checked_arithmetic_under_qemu_when_available() {
    if Command::new("qemu-aarch64")
        .arg("--version")
        .output()
        .is_err()
    {
        return;
    }
    let scratch = Scratch::new();
    let shim = scratch.0.join("shim.s");
    // Minimal Linux ABI for the test alone. The production executable normally
    // links through the selected target's C runtime and sysroot.
    fs::write(&shim, ".text\n.global _start\n_start:\n bl main\n b exit\n.global exit\nexit:\n mov x8, #93\n svc #0\n.global write\nwrite:\n mov x8, #64\n svc #0\n ret\n.global fflush\nfflush:\n mov w0, #0\n ret\n").unwrap();
    let shim_obj = scratch.0.join("shim.o");
    let built = Command::new("clang")
        .args(["-target", "aarch64-unknown-linux-gnu", "-c"])
        .arg(&shim)
        .arg("-o")
        .arg(&shim_obj)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    for (source, expected) in [
        (
            "fn main() { $n = 40; n += 2; ? n != 42 { $bad = 2147483647; bad += 1; } }",
            0,
        ),
        ("fn main() { $n = 2147483647; n += 1; }", 70),
    ] {
        let file = scratch.0.join("test.vita");
        let object = scratch.0.join("test.o");
        let executable = scratch.0.join("test");
        fs::write(&file, source).unwrap();
        let built = Command::new(env!("CARGO_BIN_EXE_vitac"))
            .args(["--target=aarch64-unknown-linux-gnu", "-O2", "-c"])
            .arg(&file)
            .arg("-o")
            .arg(&object)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let linked = Command::new("ld.lld")
            .args(["-static", "-e", "_start"])
            .arg(&shim_obj)
            .arg(&object)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            linked.status.success(),
            "{}",
            String::from_utf8_lossy(&linked.stderr)
        );
        let run = Command::new("qemu-aarch64")
            .arg(&executable)
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(expected));
        if expected == 70 {
            assert!(String::from_utf8_lossy(&run.stderr).contains("integer overflow"));
        }
    }
}
