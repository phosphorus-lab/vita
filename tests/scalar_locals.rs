mod redesign_support;

use redesign_support::{Scratch, assert_program};
use std::{fs, process::Command};
use vita::diagnostic::FailureKind;
use vita::interpreter::{self, RuntimeError};
use vita::{llvm, redesign, scalar_locals};

#[test]
fn local_copy_on_write_runs_without_allocations_after_verification() {
    let program = redesign::check(
        r#"
        $a = 5;
        $b = a;
        $i = 0;
        * i < 3 { b += i; i += 1; }
        $next = b > a ? { b }!{ a };
        b += 1;
        print(a);
        print(b);
        next
        "#,
    )
    .unwrap();
    let certificate = scalar_locals::propose(&program).unwrap();
    assert!(scalar_locals::verify(&program, &certificate));
    let (optimized, accepted) = scalar_locals::optimize(&program);
    assert_eq!(accepted, vec![certificate]);
    assert!(llvm::emit(&program).contains("call ptr @__vita_cell_new"));
    let llvm = llvm::emit(&optimized);
    assert!(!llvm.contains("@malloc"));
    assert!(llvm.contains("call { i32, i1 } @llvm.sadd.with.overflow.i32"));
    assert_program(&program, "5\n9\n8\n");
    assert_program(&optimized, "5\n9\n8\n");
}

#[test]
fn forged_certificates_cannot_elide_shared_or_escaping_storage() {
    let ordinary = redesign::check("$a = 5; $b = a; b += 1; a").unwrap();
    let shared = redesign::check("$a = 5; $b = a; &b += 1; a").unwrap();
    let certificate = scalar_locals::propose(&ordinary).unwrap();
    assert!(!scalar_locals::verify(&shared, &certificate));
    assert!(scalar_locals::optimize(&shared).1.is_empty());
    let mut missing = certificate.clone();
    missing.locals.pop();
    assert!(!scalar_locals::verify(&ordinary, &missing));
    let mut other_function = certificate.clone();
    other_function.function += 1;
    assert!(!scalar_locals::verify(&ordinary, &other_function));
    for source in [
        "fn echo($i32 x) { x } $a = 5; echo(a)",
        "$a = [1, 2]; a[0]",
        "$a = \"text\"; a",
        "fn bump($i32 x) { x += 1; } $a = 5; bump(&a); a",
    ] {
        let program = redesign::check(source).unwrap();
        assert!(scalar_locals::optimize(&program).1.is_empty(), "{source}");
    }
}

#[test]
fn verified_rewrite_keeps_checked_arithmetic_failures() {
    let program = redesign::check("$a = 2147483647; a += 1; a").unwrap();
    let (optimized, accepted) = scalar_locals::optimize(&program);
    assert_eq!(accepted.len(), 1);
    let result = interpreter::run(&program, 100_000);
    assert_eq!(interpreter::run(&optimized, 100_000), result);
    let Err(RuntimeError::Failure {
        kind: FailureKind::Overflow,
        span,
    }) = result
    else {
        panic!("unexpected interpreter result {result:?}");
    };
    for checked in [&program, &optimized] {
        let scratch = Scratch::new();
        let input = scratch.0.join("overflow.ll");
        fs::write(&input, llvm::emit(checked)).unwrap();
        for level in ["-O0", "-O2"] {
            let executable = scratch.0.join("overflow");
            let build = Command::new("clang")
                .arg(level)
                .arg(&input)
                .arg("-o")
                .arg(&executable)
                .output()
                .unwrap();
            assert!(build.status.success(), "{build:?}");

            let output = Command::new(executable).output().unwrap();
            assert_eq!(output.status.code(), Some(70));
            assert!(output.stdout.is_empty());
            assert_eq!(
                String::from_utf8(output.stderr).unwrap(),
                FailureKind::Overflow.diagnostic(span)
            );
        }
    }
}
