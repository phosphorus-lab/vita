#[path = "../../../tests/redesign_support/mod.rs"]
mod redesign_support;

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const VITAC: &str = env!("CARGO_BIN_EXE_vitac");

fn launch(directory: &Path, source: &str, mode: &str, setup: &str) -> Output {
    let mut command = Command::new("sh");
    command.current_dir(directory);
    if mode == "run" {
        command.args([
            "-c",
            &format!("{setup}\nexec \"$1\" run \"$2\" 2>&1"),
            "sh",
            VITAC,
            source,
        ]);
    } else {
        let build = Command::new(VITAC)
            .current_dir(directory)
            .args([mode, source, "-o", "program"])
            .output()
            .unwrap();
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        command.args(["-c", &format!("{setup}\nexec ./program 2>&1")]);
    }
    command.output().unwrap()
}

#[test]
fn file_replacement_can_report_errors_and_uses_the_callers_umask() {
    use std::os::unix::fs::PermissionsExt;

    let work = redesign_support::Scratch::new();
    fs::write(
        work.0.join("write.vita"),
        r#"
        #stdlib::{file, io};
        fn main() {
            file::write("new.txt", "first");
            io::writeln(file::try_write("missing/leaf", "lost") => {
                Ok(_) => false, Err(_) => true,
            });
            io::writeln(file::try_write("", "lost") => {
                Ok(_) => false, Err(_) => true,
            });
            io::writeln(file::try_write("new.txt", "updated").unwrap());
            io::writeln(file::try_write("read-only", "bad") => {
                Ok(_) => false, Err(_) => true,
            });
        }
    "#,
    )
    .unwrap();
    let readonly = work.0.join("read-only");
    for (mask, expected_mode) in [("0022", 0o644), ("0027", 0o640)] {
        for mode in ["run", "-O0", "-O2"] {
            let destination = work.0.join("new.txt");
            fs::write(&readonly, "safe").unwrap();
            fs::set_permissions(&readonly, fs::Permissions::from_mode(0o444)).unwrap();
            let can_write = fs::OpenOptions::new().write(true).open(&readonly).is_ok();
            let out = launch(&work.0, "write.vita", mode, &format!("umask {mask}"));
            let output = String::from_utf8(out.stdout).unwrap();
            assert!(out.status.success(), "{mode}: {output}");
            assert_eq!(output, format!("true\ntrue\ntrue\n{}\n", !can_write));
            assert_eq!(fs::read(&destination).unwrap(), b"updated");
            assert_eq!(
                fs::metadata(&destination).unwrap().permissions().mode() & 0o777,
                expected_mode
            );
            assert_eq!(
                fs::read(&readonly).unwrap(),
                if can_write { &b"bad"[..] } else { b"safe" }
            );
            assert!(fs::read_dir(&work.0).unwrap().all(|entry| {
                !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".vita-")
            }));
            fs::remove_file(destination).unwrap();
            fs::remove_file(&readonly).unwrap();
        }
    }
}

#[test]
fn bad_syntax_and_missing_methods_give_actionable_diagnostics() {
    let work = redesign_support::Scratch::new();
    fs::write(work.0.join("leaf.vita"), "@fn broken() {\n  [1][0 +]\n}").unwrap();
    for (source, expected) in [
        (
            "enum E { Multi(i32, i32) }",
            "an enum variant takes one payload",
        ),
        (
            "fn main() { $n = 1; $x = n as i64; }",
            "does not support `as` casts",
        ),
        (
            "fn main() { * i:0..=2 {} }",
            "range iteration is unsupported",
        ),
        (
            "fn main() { \"a,b\".split(\",\"); }",
            "import `#stdlib::string;`",
        ),
        (
            "fn main() { $r: Result<i32, str> = Ok(1); r.is_ok(); }",
            "has no method `is_ok`",
        ),
        (
            "fn main() { $wide = 1.0e300; }",
            "unsuffixed floats default to f32",
        ),
        ("#leaf; fn main() { leaf::broken(); }", "leaf.vita:2:"),
    ] {
        fs::write(work.0.join("main.vita"), source).unwrap();
        let out = Command::new(VITAC)
            .current_dir(&work.0)
            .args(["check", "main.vita"])
            .output()
            .unwrap();
        let stderr = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(2), "{source}: {stderr}");
        assert!(stderr.contains(expected), "{source}: {stderr}");
        if source.starts_with("#leaf") {
            assert!(!stderr.contains("main.vita"), "{stderr}");
        }
    }
}

#[test]
fn array_fields_can_rebind_and_imported_checks_preserve_output_order() {
    let work = redesign_support::Scratch::new();
    fs::write(
        work.0.join("leaf.vita"),
        "@fn pick(items: str[]) {\n items[2]\n}",
    )
    .unwrap();
    fs::write(
        work.0.join("main.vita"),
        r#"
        #stdlib::io;
        #leaf;
        struct S { items: str[] }
        fn main() {
            $s = S { items = ["a"] };
            $saved = s;
            s.items = ["b", "c"];
            io::writeln(s.items.len());
            io::writeln(saved.items.len());
            io::writeln(leaf::pick(s.items));
        }
    "#,
    )
    .unwrap();
    for mode in ["run", "-O0", "-O2"] {
        let out = launch(&work.0, "main.vita", mode, "");
        let output = String::from_utf8(out.stdout).unwrap();
        assert_eq!(out.status.code(), Some(70), "{mode}: {output}");
        assert!(
            output.starts_with("2\n1\nvita: index out of bounds at "),
            "{mode}: {output}"
        );
        assert!(output.contains("leaf.vita:2:"), "{mode}: {output}");
    }
}

#[test]
fn default_run_supports_larger_workloads_and_bounded_recursion() {
    let work = redesign_support::Scratch::new();
    fs::write(
        work.0.join("run.vita"),
        r#"
        #stdlib::io;
        enum Chain { End, Link(Node) }
        struct Node { next: Chain }
        fn depth(chain: Chain) -> usize {
            chain => { Chain::End => 0, Chain::Link(node) => 1 + depth(node.next), }
        }
        fn build(n: usize) -> Chain {
            $chain = Chain::End;
            $i: usize = 0;
            * i < n {
                chain = Chain::Link(Node { next = chain });
                i += 1;
            }
            chain
        }
        fn main() {
            $i: usize = 0;
            * i < 1000000 { i += 1; }
            io::writeln(depth(build(400)));
        }
    "#,
    )
    .unwrap();
    let out = launch(&work.0, "run.vita", "run", "");
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(out.stdout, b"400\n");
    let limited = Command::new(VITAC)
        .current_dir(&work.0)
        .args(["run", "run.vita", "--fuel", "10"])
        .output()
        .unwrap();
    assert_eq!(limited.status.code(), Some(2));
    assert!(
        String::from_utf8(limited.stderr)
            .unwrap()
            .contains("interpreter fuel exhausted")
    );
}

#[test]
fn deep_mutual_recursion_reports_stack_exhaustion_without_losing_stdout() {
    let work = redesign_support::Scratch::new();
    fs::write(
        work.0.join("deep.vita"),
        r#"
        #stdlib::io;
        fn a(n: usize) -> usize {
            ? n == 0 { return 0; }
            1 + b(n - 1)
        }
        fn b(n: usize) -> usize {
            ? n == 0 { return 0; }
            1 + a(n - 1)
        }
        fn main() {
            io::writeln("before");
            io::writeln(a(1000000));
        }
    "#,
    )
    .unwrap();
    for mode in ["run", "-O0", "-O2"] {
        let out = launch(&work.0, "deep.vita", mode, "ulimit -s 1024");
        let output = String::from_utf8(out.stdout).unwrap();
        let engine = if mode == "run" {
            "interpreter"
        } else {
            "native"
        };
        assert_eq!(
            out.status.code(),
            Some(if mode == "run" { 2 } else { 70 }),
            "{mode}: {output}"
        );
        assert!(
            output.starts_with(&format!("before\nvita: {engine} stack limit reached")),
            "{mode}: {output}"
        );
    }
}
