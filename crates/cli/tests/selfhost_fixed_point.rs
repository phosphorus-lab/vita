use std::{fs, path::Path, process::Command};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

fn success(command: &mut Command) -> Vec<u8> {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{command:?}\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
fn native_vita_core_reproduces_its_source_without_the_bootstrap_compiler() {
    let scratch = Scratch::new();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let compiler = env!("CARGO_BIN_EXE_vitac");
    let output = scratch.0.join("bootstrap");
    success(
        Command::new("sh")
            .arg(workspace.join("selfhost/bootstrap.sh"))
            .arg(&output)
            .env("VITAC", compiler),
    );
    let stage2 = output.join("vitac-stage2");
    let stage3 = output.join("vitac-stage3");
    let stage4 = output.join("vitac-stage4");
    let core = output.join("core.vita");
    let ir = fs::read(output.join("stage2.ll")).unwrap();
    assert_eq!(ir, fs::read(output.join("stage3.ll")).unwrap());
    assert_eq!(fs::read(&stage3).unwrap(), fs::read(&stage4).unwrap());
    assert_eq!(
        success(
            Command::new(&stage4)
                .env("PATH", "")
                .arg("emit-llvm")
                .arg(&core)
        ),
        ir,
    );
    assert!(
        success(
            Command::new(&stage3)
                .env("PATH", "")
                .arg("check")
                .arg(&core)
        )
        .is_empty()
    );

    let input = scratch.0.join("data.txt");
    fs::write(&input, "hello ก").unwrap();
    let sample = scratch.0.join("sample.vita");
    fs::write(
        &sample,
        r#"
#stdlib::{io, file, process};
fn fib(n: i32) -> i32 {
    ? n <= 1 { return n; }
    return fib(n - 1) + fib(n - 2);
}
fn identity(value: str) -> str { return value; }
fn main() {
    $sum: i32 = 0;
    * i: -2..=3 { ? i == 0 { continue; } sum += i; }
    print(sum);
    * n: 2147483647..=2147483647 { print(n); }
    print(fib(10));
    print(7u64 << 3);
    print(-8i64 >> 2);
    print(7 ^ 3);
    $data = identity(file::read(process::arg(1)));
    $alias = data;
    $i: i32 = 0;
    * i < 1000 {
        data = str::format("{{}} {} {}", alias, i);
        ? data.slice(3, 8) != "hello" { process::exit(5); }
        i += 1;
    }
    print(alias);
    print(data);
    print(alias.byte_len());
    print(alias.byte_at(0));
    print(true ? { 42 }! { 1 / 0 });
    ? false && (1 / 0 == 0) { print(0); }! { io::writeln(); }
}
"#,
    )
    .unwrap();
    let expected = success(
        Command::new(compiler)
            .arg("run")
            .arg(&sample)
            .arg("--")
            .arg(&input),
    );
    let sample_ir = success(
        Command::new(&stage2)
            .env("PATH", "")
            .arg("emit-llvm")
            .arg(&sample),
    );
    assert_eq!(
        sample_ir,
        success(
            Command::new(&stage4)
                .env("PATH", "")
                .arg("emit-llvm")
                .arg(&sample)
        )
    );
    let ll = scratch.0.join("sample.ll");
    fs::write(&ll, sample_ir).unwrap();
    success(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output"])
            .arg(&ll),
    );
    for level in ["-O0", "-O2"] {
        let binary = scratch.0.join(format!("sample-{level}"));
        success(
            Command::new("clang")
                .arg(level)
                .arg("-pthread")
                .arg(&ll)
                .arg("-o")
                .arg(&binary),
        );
        assert_eq!(success(Command::new(&binary).arg(&input)), expected);
        fs::write(&input, [0xed, 0xa0, 0x80]).unwrap();
        assert_eq!(
            Command::new(&binary)
                .arg(&input)
                .output()
                .unwrap()
                .status
                .code(),
            Some(70)
        );
        fs::write(&input, "hello ก").unwrap();
    }

    for bad in [
        "fn main() { $x = 1; &x += 1; }",
        "fn main() { $x: i32 = true; }",
        "fn main() { $x = 1; $x = 2; }",
        "fn f(x: i32) -> i32 { x } fn main() { print(f()); }",
        "fn f() -> i32 { print(1); } fn main() {}",
        "fn main() { * x: 0..2 { x += 1; } }",
        "fn main() { $x = [1, 2]; }",
        "fn main() { print(2147483648); }",
    ] {
        fs::write(&sample, bad).unwrap();
        let run = Command::new(&stage3)
            .arg("emit-llvm")
            .arg(&sample)
            .output()
            .unwrap();
        assert_eq!(run.status.code(), Some(2), "{bad}: {run:?}");
        assert!(run.stdout.is_empty());
    }
    for (value, diagnostic) in [
        ("2147483647 + 1", "integer overflow"),
        ("6 / 0", "division by zero"),
        ("-2147483648 / -1", "integer overflow"),
        ("1u32 << 32", "shift count out of range"),
    ] {
        fs::write(
            &sample,
            format!("fn main() {{ print(7); print({value}); }}"),
        )
        .unwrap();
        fs::write(
            &ll,
            success(Command::new(&stage3).arg("emit-llvm").arg(&sample)),
        )
        .unwrap();
        let binary = scratch.0.join("checked-error");
        success(
            Command::new("clang")
                .args(["-O2", "-pthread"])
                .arg(&ll)
                .arg("-o")
                .arg(&binary),
        );
        let run = Command::new(&binary).output().unwrap();
        assert_eq!(run.status.code(), Some(70));
        assert_eq!(run.stdout, b"7\n");
        assert!(String::from_utf8_lossy(&run.stderr).contains(diagnostic));
    }
}
