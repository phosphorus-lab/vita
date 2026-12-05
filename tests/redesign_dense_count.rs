mod redesign_support;

use redesign_support::{Scratch, assert_program};
use std::{fs, process::Command};
use vita::diagnostic::FailureKind;
use vita::interpreter::{self, RuntimeError};
use vita::{llvm, redesign, scalar_locals};

fn program(data: &str, start: &str, end: &str, initial: &str) -> vita::Program {
    redesign::check(&format!(
        r#"
        $data: i32[] = [{data}];
        $i: usize = {start};
        $end: usize = {end};
        $count: usize = {initial};
        * i < end {{
            ? data[i] == 0 {{ count += 1; }}
            i += 1;
        }}
        print(i);
        print(count);
        "#
    ))
    .unwrap()
}

#[test]
fn dense_count_reduces_matching_elements_and_preserves_the_final_index() {
    for (start, expected) in [("1", "4\n9\n"), ("5", "5\n7\n")] {
        let original = program("0, 0, 2, 0", start, "4", "7");
        let (promoted, _) = scalar_locals::optimize(&original);
        let ir = llvm::emit(&promoted);
        assert!(ir.contains("dense.count.sum"), "{ir}");
        assert_program(&original, expected);
        assert_program(&promoted, expected);
    }
}

#[test]
fn dense_count_falls_back_and_preserves_ordered_failures() {
    let max = "18446744073709551615";
    let no_matches = program("1, 1", "0", "2", max);
    let (promoted, _) = scalar_locals::optimize(&no_matches);
    assert_program(&promoted, &format!("2\n{max}\n"));

    for (data, initial, expected_kind) in [
        ("0, 0", max, FailureKind::Overflow),
        ("1, 1", max, FailureKind::Bounds),
        ("0, 0", "0", FailureKind::Bounds),
    ] {
        let original = program(data, "0", "3", initial);
        let (promoted, _) = scalar_locals::optimize(&original);
        let ir = llvm::emit(&promoted);
        assert!(ir.contains("dense.count.sum"), "{ir}");
        let (error, stdout) = interpreter::execute(&original, 1000);
        let Err(RuntimeError::Failure { kind, span }) = error else {
            panic!("expected a checked failure, got {error:?}");
        };
        assert_eq!(kind, expected_kind);
        assert!(stdout.is_empty());

        let scratch = Scratch::new();
        let input = scratch.0.join("count.ll");
        let executable = scratch.0.join("count");
        fs::write(&input, ir).unwrap();
        for level in ["-O0", "-O2"] {
            let build = Command::new("clang")
                .arg(level)
                .arg(&input)
                .arg("-o")
                .arg(&executable)
                .output()
                .unwrap();
            assert!(build.status.success(), "{build:?}");
            let run = Command::new(&executable).output().unwrap();
            assert_eq!(run.status.code(), Some(70));
            assert!(run.stdout.is_empty());
            assert_eq!(
                String::from_utf8(run.stderr).unwrap(),
                kind.diagnostic(span)
            );
        }
    }
}

#[test]
fn dense_count_retains_the_declared_width_for_values_outside_byte_storage() {
    let original = program("0, 300, 0", "1", "3", "2");
    let (promoted, _) = scalar_locals::optimize(&original);
    let ir = llvm::emit(&promoted);
    assert!(ir.contains("dense.count.sum"));
    assert!(ir.contains("alloca [3 x i32]"));
    assert_program(&original, "3\n3\n");
    assert_program(&promoted, "3\n3\n");
}

#[test]
fn dense_count_rejects_effects_inside_the_loop() {
    let original = redesign::check(
        r#"
        $data = [0, 7];
        $i: usize = 0;
        $count: usize = 0;
        * i < 2 {
            ? data[i] == 0 { print(i); count += 1; }
            i += 1;
        }
        print(count);
        "#,
    )
    .unwrap();
    let (promoted, _) = scalar_locals::optimize(&original);
    assert!(!llvm::emit(&promoted).contains("dense.count.sum"));
    assert_program(&promoted, "0\n1\n");
}
