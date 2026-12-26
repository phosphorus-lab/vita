use std::{fs, path::Path, process::Command};

#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;
use redesign_support::Scratch;

fn success(command: &mut Command) -> Vec<u8> {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
fn bootstrap_stage_compiles_checked_native_programs_without_rust_frontend() {
    let scratch = Scratch::new();
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let source = workspace.join("selfhost/src/compiler_main.vita");
    let compiler = scratch.0.join("vitac-stage1");
    let vitac = env!("CARGO_BIN_EXE_vitac");
    success(
        Command::new(vitac)
            .args(["-O2"])
            .arg(&source)
            .arg("-o")
            .arg(&compiler),
    );
    let program = scratch.0.join("program.vita");
    fs::write(
        &program,
        r#"
#stdlib::io;
fn fib(n:i32)->i32 { ? n <= 1 { return n; } fib(n-1)+fib(n-2) }
fn even(n:i32)->bool { ? n == 0 {return true;} odd(n-1) }
fn odd(n:i32)->bool { ? n == 0 {return false;} even(n-1) }
fn word(yes:bool)->str { yes ? { "ก\0\"" }! { "bad" } }
fn main() {
    $sum:i32=0;
    * i:-2..=3 { ? i==0 {continue;} sum+=i; }
    print(sum);
    * n:2147483647..=2147483647 { print(n); }
    $i=0;
    * i<5 { i+=1; ? i==3 {break;} }
    print(i);
    print(fib(12));
    print(even(10) && !odd(10));
    print(-9223372036854775808i64);
    print(18446744073709551615u64);
    $x=1.5f32; print(x*2.0); print(-0.0f32);
    print(0.0f32/0.0f32 != 0.0f32);
    $s=word(true); io::write("prefix:"); print(s); print(s=="ก\0\"");
    $value=true ? { 42 }!{ 1/0 }; print(value);
    ? false && (1/0 == 0) {print(0);}!{io::writeln();}
}
"#,
    )
    .unwrap();
    let expected = success(Command::new(vitac).arg("run").arg(&program));
    // The stage emits LLVM IR even with no executables available on PATH.
    let ir = success(
        Command::new(&compiler)
            .env("PATH", "")
            .arg("emit-llvm")
            .arg(&program),
    );
    let ir_in_interpreter = success(
        Command::new(vitac)
            .arg("run")
            .arg(&source)
            .args(["--", "emit-llvm"])
            .arg(&program),
    );
    assert_eq!(ir, ir_in_interpreter);
    let ll = scratch.0.join("stage.ll");
    fs::write(&ll, ir).unwrap();
    success(
        Command::new("opt")
            .args(["-passes=verify", "-disable-output"])
            .arg(&ll),
    );
    for opt in ["-O0", "-O2"] {
        let executable = scratch.0.join(format!("native{opt}"));
        success(
            Command::new(&compiler)
                .arg(opt)
                .arg(&program)
                .arg("-o")
                .arg(&executable),
        );
        assert_eq!(success(&mut Command::new(executable)), expected);
    }

    let text_input = scratch.0.join("text.txt");
    fs::write(&text_input, "hello ก").unwrap();
    fs::write(
        &program,
        r#"
#stdlib::{io, file, process};
@fn identity(value: str) -> str { return value; }
fn main() {
    $data = identity(file::read(process::arg(1)));
    $alias = data;
    $i = 0;
    * i < 1000 {
        data = str::format("{{}} {} {} {}", alias, i, true);
        $prefix = data.slice(3, 8);
        ? prefix != "hello" { process::exit(5); }
        i += 1;
    }
    io::writeln(alias);
    io::writeln(data);
    print(alias.byte_len());
    print(alias.byte_at(0));
    print(process::argc());
}
"#,
    )
    .unwrap();
    let executable = scratch.0.join("dynamic-text");
    success(
        Command::new(&compiler)
            .args(["-O2"])
            .arg(&program)
            .arg("-o")
            .arg(&executable),
    );
    assert_eq!(
        success(Command::new(&executable).arg(&text_input)),
        "hello ก\n{} hello ก 999 true\n9\n104\n2\n".as_bytes(),
    );
    fs::write(&text_input, [0xed, 0xa0, 0x80]).unwrap();
    let invalid_text = Command::new(&executable).arg(&text_input).output().unwrap();
    assert_eq!(invalid_text.status.code(), Some(70));

    let bad_output = scratch.0.join("existing");
    fs::write(&bad_output, b"keep this file").unwrap();
    for bad in [
        "fn main() { $x = 1; &x += 1; }",
        "fn main() { $x:i32 = true; }",
        "fn main() { $x = 1; $x = 2; }",
        "fn f(x:i32)->i32 {x} fn main() { print(f()); }",
        "fn f()->i32 {print(1);} fn main() {}",
        "fn main() { * x:0..2 { x += 1; } }",
        "fn main() { $x = [1,2]; }",
        "fn main() { print(2147483648); }",
    ] {
        fs::write(&program, bad).unwrap();
        let build = Command::new(&compiler)
            .arg(&program)
            .arg("-o")
            .arg(&bad_output)
            .output()
            .unwrap();
        assert_eq!(build.status.code(), Some(2), "{bad}: {build:?}");
        assert_eq!(fs::read(&bad_output).unwrap(), b"keep this file");
    }
    for (expression, message) in [
        ("2147483647 + 1", "integer overflow"),
        ("6 / 0", "division by zero"),
        ("-2147483648 / -1", "integer overflow"),
    ] {
        fs::write(
            &program,
            format!("fn main() {{ print(7); print({expression}); }}"),
        )
        .unwrap();
        let executable = scratch.0.join("checked-error");
        success(
            Command::new(&compiler)
                .arg(&program)
                .arg("-o")
                .arg(&executable),
        );
        let run = Command::new(executable).output().unwrap();
        assert_eq!(run.status.code(), Some(70));
        assert_eq!(run.stdout, b"7\n");
        assert!(String::from_utf8_lossy(&run.stderr).contains(message));
    }
    fs::write(
        &program,
        "fn recurse(n:i64)->i64 { recurse(n+1)+n } fn main() { print(7); print(recurse(0)); }",
    )
    .unwrap();
    let executable = scratch.0.join("stack-error");
    success(
        Command::new(&compiler)
            .arg("-O0")
            .arg(&program)
            .arg("-o")
            .arg(&executable),
    );
    let stack = Command::new(executable).output().unwrap();
    assert_eq!(stack.status.code(), Some(70));
    assert_eq!(stack.stdout, b"7\n");
    assert!(String::from_utf8_lossy(&stack.stderr).contains("stack exhausted"));
}
