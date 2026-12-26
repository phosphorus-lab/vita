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
            .env("VITAC", compiler)
            .env_remove("VITA_BOOTSTRAP_CORE"),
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

    let rebuilt = scratch.0.join("native-bootstrap");
    success(
        Command::new("sh")
            .arg(workspace.join("selfhost/bootstrap.sh"))
            .arg(&rebuilt)
            .env("VITA_BOOTSTRAP_CORE", &stage4)
            .env("VITAC", scratch.0.join("missing-production-compiler")),
    );
    assert!(!rebuilt.join("vitac-stage1").exists());
    for stage in ["vitac-stage2", "vitac-stage3", "vitac-stage4"] {
        assert_eq!(
            fs::read(rebuilt.join(stage)).unwrap(),
            fs::read(&stage4).unwrap()
        );
    }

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
        "fn main() { $x = 1; $y = &x; }",
        "fn main() { $x = 1; print(&x); }",
        "fn f(x: i32) {} fn main() { * x: 0..2 { f(&x); } }",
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
    // Exercise the real cross-function cell ABI and shared mutation in
    // separate modules. Compare against both production lowering paths.
    let modules = scratch.0.join("modules");
    fs::create_dir_all(modules.join("nested")).unwrap();
    fs::write(
        modules.join("shared.vita"),
        "@fn double(x: i32) -> i32 { x * 2 }",
    )
    .unwrap();
    fs::write(modules.join("left.vita"), "#shared; fn helper(x: i32) -> i32 { x + 1 } @fn run(x: i32) -> i32 { shared::double(helper(x)) }").unwrap();
    fs::write(modules.join("right.vita"), "#shared; fn helper(x: i32) -> i32 { x + 2 } @fn run(x: i32) -> i32 { shared::double(helper(x)) }").unwrap();
    fs::write(
        modules.join("nested/leaf.vita"),
        "@fn double(x: i32) -> i32 { x * 2 }",
    )
    .unwrap();
    fs::write(
        modules.join("sharing.vita"),
        r#"#stdlib::io;
fn inc(x: i32) -> i32 { x += 1; x }
fn bump(x: i32) { &x += 1; }
fn reset(x: i32) -> i32 { x = 20; x += 1; x }
fn identity(x: i32) -> i32 { x }
fn change(x: i32) -> i32 { &x += 10; return 3; }
fn observe(x: i32, y: i32) -> i32 { x + y }
fn text_change(x: str) -> str { &x = str::format("{}!", x); "done" }
fn text_observe(x: str, y: str) -> str { str::format("{} {}", x, y) }
fn ping(x: i32, n: i32) -> i32 {
    ? n == 0 { return x; }
    x += 1;
    return pong(&x, n - 1);
}
fn pong(x: i32, n: i32) -> i32 {
    ? n == 0 { return x; }
    &x += 2;
    return ping(&x, n - 1);
}
@fn exercise() {
    $a = 5; $b = a; &b += 1; print(a);
    $detached = inc(a); print(a); print(detached);
    $linked = inc(&a); print(a); bump(linked); print(a);
    $result = reset(&a); print(a); print(result);
    $returned = identity(a); &returned += 1; print(a);
    b = 20; &b += 1; print(a); print(b);
    $chosen = true ? { a }! { b }; &chosen += 1; print(a);
    $value = a + change(a); print(value); print(a);
    print(observe(a, change(a))); print(a);
    &a += change(a); print(a);
    $text = str::format("{}", "hello"); $other = text;
    print(str::format("{} {}", text, text_change(text))); print(other);
    print(text_observe(text, text_change(text))); print(other);
    &other = other; print(text);
    $saved = 0;
    * i: 1..=3 { saved = i; &saved += 10; print(i); }
    print(saved);
    $recursive = 0;
    $linked_result = ping(&recursive, 5);
    print(recursive); print(linked_result); &linked_result += 1; print(recursive);
    $independent = ping(recursive, 3); print(recursive); print(independent);
}
"#,
    )
    .unwrap();
    let entry = modules.join("main.vita");
    fs::write(
        &entry,
        r#"
#left;
#right;
#nested::leaf;
#sharing;
fn helper(x: i32) -> i32 { x + 100 }
fn main() {
    print(left::run(1)); print(right::run(2)); print(leaf::double(3)); print(helper(4));
    sharing::exercise();
}
"#,
    )
    .unwrap();
    let expected = success(Command::new(compiler).arg("run").arg(&entry));
    assert_eq!(expected, b"4\n8\n6\n104\n6\n6\n7\n7\n8\n8\n21\n9\n9\n21\n10\n13\n20\n33\n30\n33\nhello done\nhello!\nhello!! done\nhello!!\nhello!!\n11\n12\n13\n13\n7\n7\n8\n8\n12\n");
    fs::write(
        &ll,
        success(
            Command::new(&stage4)
                .env("PATH", "")
                .arg("emit-llvm")
                .arg(&entry),
        ),
    )
    .unwrap();
    success(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output"])
            .arg(&ll),
    );
    for level in ["-O0", "-O2"] {
        let native = scratch.0.join(format!("module-{level}"));
        success(
            Command::new("clang")
                .args([level, "-pthread"])
                .arg(&ll)
                .arg("-o")
                .arg(&native),
        );
        assert_eq!(success(&mut Command::new(&native)), expected);
        let production = scratch.0.join(format!("production-module-{level}"));
        success(
            Command::new(compiler)
                .arg(level)
                .arg(&entry)
                .arg("-o")
                .arg(&production),
        );
        assert_eq!(success(&mut Command::new(&production)), expected);
    }
    fs::write(modules.join("cycle.vita"), "#main; @fn run() {} ").unwrap();
    for bad in [
        "#left; fn main() { print(left::helper(1)); }",
        "#left; #left; fn main() {}",
        "#cycle; fn main() {}",
        "#missing; fn main() {}",
    ] {
        fs::write(&entry, bad).unwrap();
        let result = Command::new(&stage4)
            .arg("emit-llvm")
            .arg(&entry)
            .output()
            .unwrap();
        assert!(!result.status.success(), "accepted {bad}");
        assert!(result.stdout.is_empty());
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
