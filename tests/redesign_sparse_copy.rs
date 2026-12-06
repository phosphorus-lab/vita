mod redesign_support;

use redesign_support::{assert_native_failure, assert_program};
use vita::diagnostic::FailureKind;
use vita::{llvm, redesign};

// Runtime helpers also detach maps. Only calls made by the lowered Vita
// functions indicate whether the copy in these programs was materialized.
fn detaches_in_user_code(module: &str) -> bool {
    module.split("\ndefine ").any(|definition| {
        let Some((signature, body)) = definition.split_once('\n') else {
            return false;
        };
        signature.contains("@__vita_function_")
            && (body.contains("call ptr @__vita_map_unique(")
                || body.contains("call ptr @__vita_map_write_scalar("))
    })
}

#[test]
fn sparse_copy_reads_match_coordinates_and_keep_shared_scalar_values() {
    let program = redesign::check(
        r#"
        $left: i64[2] = [5, 6];
        $right: i64[2] = [7, 8];
        $matrix = [left, right, left];
        $alias = matrix[0][0];
        $i: usize = 0;
        * i < 1 {
            $copy = matrix;
            $chosen = i + 1;
            copy[i][chosen] += 4;
            &alias += 3;
            print(copy[i][chosen]);
            print(matrix[i][chosen]);
            print(copy[0][0]);
            print(copy[1][0]);
            print(copy[1][1]);
            print(copy[2][1]);
            i += 1;
        }
        print(matrix[0][1]);
        "#,
    )
    .unwrap();
    let ir = llvm::emit(&program);
    assert!(!detaches_in_user_code(&ir));
    let legacy = llvm::emit_with_lowering_options(
        &program,
        llvm::LoweringOptions {
            native_proofs: false,
            ..Default::default()
        },
    );
    assert!(detaches_in_user_code(&legacy));
    assert_program(&program, "10\n6\n8\n7\n8\n6\n6\n");
}

#[test]
fn sparse_copy_keeps_update_checks_before_later_reads() {
    for (write, read, failure) in [
        ("copy[0][index] = 9;", "copy[0][0]", FailureKind::Bounds),
        ("copy[0][0] = 9;", "copy[0][index]", FailureKind::Bounds),
        ("copy[0][0] += 1;", "copy[0][0]", FailureKind::Overflow),
    ] {
        let program = redesign::check(&format!(
            r#"
            $row: i64[1] = [9223372036854775807];
            $matrix = [row];
            $index: usize = 1;
            * index == 1 {{
                $copy = matrix;
                print(42);
                {write}
                print({read});
                index += 1;
            }}
            print(matrix[0][0]);
            "#
        ))
        .unwrap();
        let ir = llvm::emit(&program);
        assert!(!detaches_in_user_code(&ir));
        assert_native_failure(&program, failure);
    }
}

#[test]
fn sparse_copy_keeps_reference_escapes_and_shared_array_writes_on_normal_path() {
    let program = redesign::check(
        r#"
        $row = [5, 6];
        $i: usize = 0;
        * i < 1 {
            $copy = row;
            copy[0] = 9;
            $escaped = copy[0];
            &copy[0] += 1;
            print(escaped);
            i += 1;
        }
        print(row[0]);
        "#,
    )
    .unwrap();
    let ir = llvm::emit(&program);
    assert!(detaches_in_user_code(&ir));
    assert_program(&program, "10\n5\n");
}

#[test]
fn ordinary_copy_clears_the_grant_from_a_shared_source_parameter() {
    let program = redesign::check(
        r#"
        fn sample(matrix: i64[][]) {
            $i: usize = 0;
            * i < 1 {
                $copy = matrix;
                copy[0][i] += 2;
                print(copy[0][i]);
                print(matrix[0][i]);
                i += 1;
            }
            print(matrix[0][0]);
        }
        $row: i64[] = [6];
        $matrix: i64[][] = [row];
        sample(&matrix);
        print(matrix[0][0]);
        "#,
    )
    .unwrap();
    assert!(!detaches_in_user_code(&llvm::emit(&program)));
    assert_program(&program, "8\n6\n6\n6\n");
}

#[test]
fn expression_block_can_return_the_copy_after_a_scalar_read() {
    let program = redesign::check(
        r#"
        $row = [5, 6];
        $out = true ? {
            $copy = row;
            copy[0] = 9;
            print(copy[0]);
            copy
        }! { row };
        print(out[0]);
        "#,
    )
    .unwrap();
    assert!(detaches_in_user_code(&llvm::emit(&program)));
    assert_program(&program, "9\n9\n");
}
