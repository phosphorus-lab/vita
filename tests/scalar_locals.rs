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
        "fn echo(x: i32) { x } $a = 5; echo(a)",
        "$a = [1, 2]; a[0]",
        "$a = \"text\"; a",
        "fn bump(x: i32) { x += 1; } $a = 5; bump(&a); a",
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

#[test]
fn promotes_counters_in_a_function_with_checked_array_access() {
    let program = redesign::check(
        r#"
        $values: i32[] = [0, 0, 0, 0];
        $i: usize = 0;
        $count: i32 = 0;
        * i < values.len() {
            values[i] = 1;
            count += values[i];
            i += 1;
        }
        count
        "#,
    )
    .unwrap();
    let (optimized, certificates) = scalar_locals::optimize(&program);
    assert_eq!(certificates[0].locals, [1, 2]);
    assert!(scalar_locals::verify(&program, &certificates[0]));
    let native = llvm::emit(&optimized);
    assert!(native.contains("llvm.uadd.with.overflow.i64"));
    assert!(!native.contains("call ptr @__vita_cell_update"));
    assert_program(&program, "4\n");
    assert_program(&optimized, "4\n");
}

#[test]
fn forged_mixed_certificates_cannot_promote_cells_aliased_by_arrays() {
    let program = redesign::check(
        r#"
        $source: i32 = 5;
        $values: i32[] = [source];
        $borrowed: i32 = values[0];
        $independent: i32 = 3;
        &values[0] += 5;
        print(source);
        print(borrowed);
        independent
        "#,
    )
    .unwrap();
    let (optimized, certificates) = scalar_locals::optimize(&program);
    let certificate = &certificates[0];
    assert_eq!(certificate.locals, [3]);
    for locals in [vec![0, 3], vec![2, 3], vec![3, 3], vec![3, 4]] {
        let mut forged = certificate.clone();
        forged.locals = locals;
        assert!(!scalar_locals::verify(&program, &forged));
    }
    assert_program(&program, "10\n10\n3\n");
    assert_program(&optimized, "10\n10\n3\n");
}

#[test]
fn callable_promotion_preserves_parameter_identity_and_returned_cells() {
    let original = redesign::check(
        r#"
        fn hold(x: i32) -> i32 {
            $count: usize = 0;
            * count < 3 { count += 1; }
            &x += 1;
            x
        }
        $a = 6;
        $out = hold(&a);
        &out += 2;
        print(a); print(out);
    "#,
    )
    .unwrap();
    let (optimized, proofs) = scalar_locals::optimize(&original);
    let cert = proofs
        .iter()
        .find(|c| c.function != original.entry)
        .unwrap();
    let p = original.functions[cert.function].parameters[0];
    let mut forged = cert.clone();
    forged.locals.push(p);
    forged.locals.sort_unstable();
    assert!(!scalar_locals::verify(&original, &forged));
    assert_program(&original, "9\n9\n");
    assert_program(&optimized, "9\n9\n");
}
