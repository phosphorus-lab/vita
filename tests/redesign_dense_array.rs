mod redesign_support;

use redesign_support::assert_program;

#[test]
fn dense_local_array_uses_native_storage() {
    let program = vita::redesign::check(
        r#"
        $data: i32[] = [4, 5, 6];
        $i: usize = 1;
        data[i] = data[0] + 3;
        &data[i] += 2;
        print(data[i]);
        "#,
    )
    .unwrap();
    let ir = vita::llvm::emit(&program);
    assert!(ir.contains("alloca [3 x i32]"), "{ir}");
    assert!(!ir.contains("call ptr @__vita_packed_array_new"));
    assert_program(&program, "9\n");
}

#[test]
fn local_array_can_keep_shared_element_identity() {
    let program = vita::redesign::check(
        r#"
        $data = [4, 5, 6];
        $old = data[1];
        &data[1] += 2;
        print(old);
        data[1] = 9;
        print(old);
        print(data[1]);
        "#,
    )
    .unwrap();
    let ir = vita::llvm::emit(&program);
    assert!(ir.contains("call ptr @__vita_packed_array_new"));
    assert_program(&program, "7\n7\n9\n");
}

#[test]
fn dense_usize_array_uses_native_storage() {
    let program = vita::redesign::check(
        r#"
        $offsets: usize[] = [20, 30];
        $i: usize = 1;
        offsets[i] = offsets[0] + 13;
        print(offsets[i]);
        "#,
    )
    .unwrap();
    let ir = vita::llvm::emit(&program);
    assert!(ir.contains("alloca [2 x i64]"));
    assert_program(&program, "33\n");
}

#[test]
fn dense_array_checks_destination_before_rhs() {
    use redesign_support::Scratch;
    use std::process::Command;
    use vita::{diagnostic::FailureKind, interpreter::RuntimeError};

    let program = vita::redesign::check(
        r#"
        fn right() -> i32 {
            print(999);
            1
        }
        $a = [1, 2];
        $i: usize = 3;
        a[i] = right() + 0;
        "#,
    )
    .unwrap();
    let (result, output) = vita::interpreter::execute(&program, 1000);
    let Err(RuntimeError::Failure { kind, span }) = result else {
        panic!("expected a checked bounds failure, got {result:?}");
    };
    assert_eq!(kind, FailureKind::Bounds);
    assert!(output.is_empty());

    let scratch = Scratch::new();
    let input = scratch.0.join("bounds.ll");
    let executable = scratch.0.join("bounds");
    let ir = vita::llvm::emit(&program);
    assert!(ir.contains("alloca [2 x i32]"));
    std::fs::write(&input, ir).unwrap();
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

#[test]
fn byte_literal_stores_allow_narrow_storage() {
    let program = vita::redesign::check(
        r#"
        $data = [0, 255, 5];
        $offsets: usize[] = [128, 0];
        $i: usize = 0;
        data[i] = 254;
        offsets[i + 1] = 255;
        print(data[i] + data[1]);
        print(offsets[i] + offsets[1]);
        "#,
    )
    .unwrap();
    let ir = vita::llvm::emit(&program);
    assert!(ir.contains("alloca [3 x i8]"));
    assert!(ir.contains("alloca [2 x i8]"));
    assert!(ir.contains("zext i8") && ir.contains("to i32") && ir.contains("to i64"));
    assert_program(&program, "509\n383\n");
}

#[test]
fn negative_or_wide_values_keep_full_width_dense_storage() {
    let program = vita::redesign::check(
        r#"
        $negative = [1, 0];
        $wide = [1, 0, 0];
        negative[0] = -1;
        wide[0] = 256;
        print(negative[0]);
        print(wide[0]);
        "#,
    )
    .unwrap();
    let ir = vita::llvm::emit(&program);
    assert!(ir.contains("alloca [2 x i32]"));
    assert!(ir.contains("alloca [3 x i32]"));
    assert_program(&program, "-1\n256\n");
}

#[test]
fn local_array_updates_inside_an_operand_preserve_the_captured_map() {
    let program = vita::redesign::check(
        r#"
        $a = [1, 2];
        a[0] = true ? { a[1] = 33; 7 }! { 9 };
        print(a[0]); print(a[1]);

        $b = [1, 2, 3];
        print(b[true ? { b[1] = 33; 1 }! { 0 }]);
        print(b[1]);

        $c = [1, 2, 3, 4];
        &c[0] += true ? { c[0] = 33; 7 }! { 9 };
        print(c[0]);
        "#,
    )
    .unwrap();
    let ir = vita::llvm::emit(&program);
    assert_eq!(ir.matches("call ptr @__vita_packed_array_new").count(), 3);
    assert_program(&program, "7\n2\n2\n33\n33\n");
}

#[test]
fn direct_cell_array_update_compound_write_keeps_declared_width() {
    use vita::ir::{CellProjection, Statement};

    let mut program = vita::redesign::check(
        r#"
        $data = [255, 0];
        &data[0] += 1;
        print(data[0]);
        "#,
    )
    .unwrap();
    let statement = program.functions[program.entry]
        .body
        .statements
        .iter_mut()
        .find(|statement| matches!(statement, Statement::CellPathUpdate { .. }))
        .unwrap();
    let Statement::CellPathUpdate {
        local,
        path,
        value,
        compound,
        shared,
        span,
    } = statement
    else {
        unreachable!();
    };
    let [CellProjection::Index(index)] = path.as_slice() else {
        unreachable!();
    };
    *statement = Statement::CellArrayUpdate {
        local: *local,
        index: *index.clone(),
        value: value.clone(),
        compound: *compound,
        shared: *shared,
        span: *span,
    };
    let ir = vita::llvm::emit(&program);
    assert!(ir.contains("alloca [2 x i32]"));
    assert_program(&program, "256\n");
}

#[test]
fn large_local_arrays_stay_off_callable_frames() {
    let source = format!(
        r#"
        fn recursive(n: usize) -> i32 {{
            $data: i32[] = [{}];
            ? n == 0 {{ return data[0] + 0; }}
            data[0] = 1;
            data[0] + recursive(n - 1)
        }}
        print(recursive(3));
        "#,
        "0,".repeat(1025)
    );
    let program = vita::redesign::check(&source).unwrap();
    let ir = vita::llvm::emit(&program);
    assert!(!ir.contains("alloca [1025 x i8]"));
    assert!(ir.contains("call ptr @__vita_packed_array_new"));
    assert_program(&program, "3\n");
}
