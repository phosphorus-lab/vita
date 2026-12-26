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
    let object = scratch.0.join("main.o");
    for (target, program) in [
        (
            "aarch64-apple-darwin",
            r#"#stdlib::process; print(process::run("echo", ["hello"]));"#,
        ),
        (
            "aarch64-apple-darwin",
            r#"#stdlib::net; net::resolve("localhost");"#,
        ),
        (
            "x86_64-pc-windows-msvc",
            "#stdlib::process; print(process::arg(0));",
        ),
        (
            "aarch64-unknown-linux-gnu",
            r#"#stdlib::process; print(process::run("echo", ["hello"]));"#,
        ),
    ] {
        fs::write(&source, program).unwrap();
        let result = Command::new(env!("CARGO_BIN_EXE_vitac"))
            .args(["--target", target, "-c"])
            .arg(&source)
            .arg("-o")
            .arg(&object)
            .output()
            .unwrap();
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("portable target"),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(!object.exists());
    }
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

#[test]
fn portable_text_input_and_selected_services_emit_real_objects() {
    let scratch = Scratch::new();
    let source = scratch.0.join("main.vita");
    let common = r#"
        #stdlib::{io, process, string, bytes};
        fn main() {
            print(str::format("{} {}", 1.25f32, "ไทย".upper()));
            print(bytes::Buffer::from_utf8("text").to_hex());
            f16::parse("1.5") => { Ok(v) => print(v), Err(e) => print(e), };
            io::readln() => { Ok(v) => print(v), Err(e) => print(e), };
            io::read() => { Ok(v) => print(v), Err(e) => print(e), };
            process::error("test");
        }
    "#;
    let posix = r#"
        #stdlib::{file, env, process, time, random};
        fn main() {
            print(file::cwd());
            print(file::absolute("."));
            print(env::set("VITA_TEST", "value"));
            print(process::arg(0));
            print(time::now_ns() > 0);
            print(time::monotonic_ns() > 0);
            print(time::sleep_ns(1000));
            random::secure_hex(3) => { Ok(v) => print(v.byte_len()), Err(e) => print(e), };
        }
    "#;
    for target in [
        "aarch64-unknown-linux-gnu",
        "x86_64-pc-windows-msvc",
        "aarch64-pc-windows-msvc",
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
    ] {
        let object = scratch.0.join(format!("{target}.o"));
        let ir = scratch.0.join(format!("{target}.ll"));
        for (index, program) in [common, posix].into_iter().enumerate() {
            if target.contains("windows") && index == 1 {
                continue;
            }
            fs::write(&source, program).unwrap();
            for mode in ["-O0", "-O2"] {
                let built = Command::new(env!("CARGO_BIN_EXE_vitac"))
                    .args(["--target", target, "-c", mode])
                    .arg(&source)
                    .arg("-o")
                    .arg(&object)
                    .output()
                    .unwrap();
                assert!(
                    built.status.success(),
                    "{target}: {}",
                    String::from_utf8_lossy(&built.stderr)
                );
                let emitted = Command::new(env!("CARGO_BIN_EXE_vitac"))
                    .args(["emit-llvm", "--target", target])
                    .arg(&source)
                    .arg("-o")
                    .arg(&ir)
                    .output()
                    .unwrap();
                assert!(
                    emitted.status.success(),
                    "{target}: {}",
                    String::from_utf8_lossy(&emitted.stderr)
                );
                assert!(
                    Command::new("opt")
                        .args(["-passes=verify", "-disable-output"])
                        .arg(&ir)
                        .status()
                        .unwrap()
                        .success()
                );
            }
            let ir = fs::read_to_string(&ir).unwrap();
            assert!(
                !ir.contains("@posix_spawnp"),
                "unused application services must not leak through"
            );
            if target.contains("windows") {
                assert!(ir.contains("@__acrt_iob_func"));
                assert!(ir.contains("@__stdio_common_vsprintf"));
                assert!(ir.contains("@__vita_binary_streams"));
                assert!(!ir.contains("declare i64 @getline"));
            }
            if target.contains("apple") && index == 1 {
                assert!(ir.contains("@__vita_clock_gettime"));
                assert!(ir.contains("@getentropy"));
                assert!(ir.contains("@__error"));
            }
        }
    }
}

#[test]
fn aarch64_hosted_services_execute_against_a_real_glibc_sysroot_when_available() {
    use std::io::Write;
    use std::process::Stdio;
    let Some(sysroot) = std::env::var_os("VITA_AARCH64_SYSROOT") else {
        return;
    };
    let Some(loader_root) = std::env::var_os("VITA_AARCH64_LOADER_ROOT") else {
        return;
    };
    let scratch = Scratch::new();
    let source = scratch.0.join("hosted.vita");
    fs::write(&source, r#"
        #stdlib::{file, env, process, time, random, io, bytes};
        fn require(ok: bool) { ? !ok { process::exit(3); } }
        fn status(value: Result<bool, str>) {
            value => { Ok(ok) => require(ok), Err(reason) => { process::error(reason); process::exit(4); } };
        }
        fn recurse(n: i32) -> i32 {
            ? n == 0 { return 0; }
            1 + recurse(n - 1)
        }
        fn main() {
            require(process::arg(1) == "hello world");
            require(env::set("VITA_CROSS_TEST", "ไทย🦀"));
            env::get("VITA_CROSS_TEST") => { Ok(v) => require(v == "ไทย🦀"), Err(_) => process::exit(5), };
            require(env::unset("VITA_CROSS_TEST"));
            require(!env::has("VITA_CROSS_TEST"));
            require(time::now_ns() > 0);
            $start = time::monotonic_ns();
            require(time::sleep_ns(1000000));
            require(time::monotonic_ns() - start >= 1000000);
            random::secure_hex(300) => { Ok(v) => require(v.byte_len() == 600), Err(_) => process::exit(6), };
            require(recurse(20) == 20);
            require(4.0f128.sqrt() == 2.0f128);
            f128::parse("1.5") => { Ok(v) => require(v == 1.5f128), Err(_) => process::exit(7), };
            file::ensure_dir("data");
            file::create("data/test", "ไทย\0Vita");
            require(file::is_dir("data"));
            require(file::is_file("data/test"));
            require(file::read("data/test") == "ไทย\0Vita");
            status(file::try_write("data/test", "updated"));
            require(file::read("data/test") == "updated");
            status(file::sync("data/test"));
            status(file::sync_dir("data"));
            file::list_dir("data") => { Ok(v) => require(v.len() == 1 && v[0] == "test"), Err(_) => process::exit(8), };
            file::open("data/test", "read") => {
                Ok(handle) => {
                    handle.read_to_end() => { Ok(v) => require(v.to_hex() == "75706461746564"), Err(_) => process::exit(9), };
                    status(handle.close());
                },
                Err(_) => process::exit(10),
            };
            file::remove_file("data/test");
            file::remove_dir("data");
            io::readln() => { Ok(v) => print(v), Err(v) => print(v), };
            io::read() => { Ok(v) => print(v), Err(v) => print(v), };
            io::readln() => { Ok(v) => print(v), Err(v) => print(v), };
            io::readln() => { Ok(v) => print(v), Err(v) => print(v), };
        }
    "#).unwrap();
    for level in ["-O0", "-O2"] {
        let executable = scratch.0.join(format!("hosted{level}"));
        let built = Command::new(env!("CARGO_BIN_EXE_vitac"))
            .args(["--target", "aarch64-unknown-linux-gnu", "--sysroot"])
            .arg(&sysroot)
            .arg(level)
            .arg(&source)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let mut child = Command::new("qemu-aarch64")
            .arg("-L")
            .arg(&loader_root)
            .arg(&executable)
            .arg("hello world")
            .current_dir(&scratch.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"first\r\n\x1atail\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.stdout, b"first\n\x1a\ntail\nend of input\n");
    }
}

#[test]
fn darwin_file_services_use_inode64_layout_and_portable_native_flags() {
    let scratch = Scratch::new();
    let source = scratch.0.join("file.vita");
    fs::write(
        &source,
        r#"
        #stdlib::{file, process, bytes};
        fn show(value: Result<bool, str>) { value => { Ok(v) => print(v), Err(e) => print(e), }; }
        fn main() {
            print(process::executable());
            print(file::cwd());
            file::ensure_dir("data");
            file::create("data/test", "ไทย\0Vita");
            print(file::read("data/test"));
            print(file::exists("data/test"));
            print(file::is_file("data/test"));
            print(file::is_dir("data"));
            show(file::try_write("data/test", "updated"));
            show(file::try_append("data/test", "!"));
            show(file::sync("data/test"));
            show(file::sync_dir("data"));
            file::list_dir("data") => { Ok(v) => print(v.len()), Err(e) => print(e), };
            file::open("data/test", "read") => {
                Ok(handle) => {
                    handle.read_to_end() => { Ok(v) => print(v.to_hex()), Err(e) => print(e), };
                    show(handle.close());
                },
                Err(e) => print(e),
            };
            $temporary = file::temp_dir("data");
            file::remove_dir(temporary);
            file::move_file("data/test", "data/moved");
            file::remove_file("data/moved");
            file::remove_dir("data");
        }
    "#,
    )
    .unwrap();
    for target in ["aarch64-apple-darwin", "x86_64-apple-darwin"] {
        let object = scratch.0.join(format!("{target}.o"));
        let ir = scratch.0.join(format!("{target}.ll"));
        let emitted = Command::new(env!("CARGO_BIN_EXE_vitac"))
            .args(["emit-llvm", "--target", target])
            .arg(&source)
            .arg("-o")
            .arg(&ir)
            .output()
            .unwrap();
        assert!(
            emitted.status.success(),
            "{target}: {}",
            String::from_utf8_lossy(&emitted.stderr)
        );
        let text = fs::read_to_string(&ir).unwrap();
        assert!(text.contains("%mode_address = getelementptr i8, ptr %stat, i64 4"));
        assert!(text.contains("%address = getelementptr i8, ptr %metadata, i64 4"));
        assert!(text.contains("%mode.short = load i16"));
        assert!(text.contains("%name = getelementptr i8, ptr %entry, i64 21"));
        assert!(text.contains("@renamex_np(ptr %from, ptr %to, i32 4)"));
        assert!(text.contains("%nofollow.native = lshr i32 %nofollow, 9"));
        assert!(text.contains("%cloexec.native = shl i32 %cloexec, 5"));
        assert!(text.contains("@_NSGetExecutablePath"));
        assert!(text.contains("atomicrmw xchg ptr @__vita_file_mutex"));
        assert!(!text.contains("@pthread_mutex_lock"));
        assert!(!text.contains("@renameat2"));
        if target.starts_with("x86_64") {
            assert!(text.contains("@stat$INODE64"));
            assert!(text.contains("@readdir$INODE64"));
        } else {
            assert!(text.contains("@stat("));
            assert!(text.contains("@readdir("));
            assert!(!text.contains("$INODE64"));
        }
        assert!(
            Command::new("opt")
                .args(["-passes=verify", "-disable-output"])
                .arg(&ir)
                .status()
                .unwrap()
                .success()
        );
        for level in ["-O0", "-O2"] {
            let built = Command::new(env!("CARGO_BIN_EXE_vitac"))
                .args(["--target", target, "-c", level])
                .arg(&source)
                .arg("-o")
                .arg(&object)
                .output()
                .unwrap();
            assert!(
                built.status.success(),
                "{target}: {}",
                String::from_utf8_lossy(&built.stderr)
            );
            let symbols = Command::new("llvm-nm")
                .arg("--undefined-only")
                .arg(&object)
                .output()
                .unwrap();
            assert!(symbols.status.success());
            let symbols = String::from_utf8_lossy(&symbols.stdout);
            assert!(symbols.contains("__NSGetExecutablePath"));
            assert!(symbols.contains("_renamex_np"));
            assert!(!symbols.contains("_pthread_mutex_lock"));
            if let Some(sdk) = std::env::var_os("VITA_MACOS_SYSROOT") {
                let executable = scratch.0.join(format!("{target}-{level}"));
                let linked = Command::new(env!("CARGO_BIN_EXE_vitac"))
                    .args(["--target", target, "--sysroot"])
                    .arg(sdk)
                    .arg(level)
                    .arg(&source)
                    .arg("-o")
                    .arg(&executable)
                    .output()
                    .unwrap();
                assert!(
                    linked.status.success(),
                    "{target}: {}",
                    String::from_utf8_lossy(&linked.stderr)
                );
            }
        }
    }
}
