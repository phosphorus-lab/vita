mod redesign_support;

use redesign_support::{assert_native_failure, assert_program};
use vita::{diagnostic::FailureKind, llvm, redesign};

#[test]
fn in_bounds_arms_reuse_the_guard_at_each_matching_access() {
    let program = redesign::check(
        r#"
        fn twice(a: i32[], i: usize) -> i32 {
            i < a.len() ? { a[i] + a[i] }! { 0 }
        }
        fn flipped(a: i32[], i: usize) -> i32 {
            a.len() <= i ? { 0 }! { a[i] + 1 }
        }
        print(twice([7], 0)); print(twice([7], 1));
        flipped([8], 0)
    "#,
    )
    .unwrap();
    assert!(
        llvm::emit(&program)
            .matches("; dominated-bounds/v1")
            .count()
            >= 3
    );
    let baseline = llvm::emit_with_lowering_options(
        &program,
        llvm::LoweringOptions {
            native_proofs: false,
            ..Default::default()
        },
    );
    assert!(!baseline.contains("; dominated-bounds/v1"));
    assert_program(&program, "14\n0\n9\n");
}

#[test]
fn rebinds_and_different_indices_keep_the_checked_failure() {
    for body in ["a[i + 1] + 1", "i = 1; a[i] + 1", "a = [0; 0]; a[i] + 1"] {
        let program = redesign::check(&format!(
            "fn f(a: i32[], i: usize) -> i32 {{ i < a.len() ? {{ {body} }}! {{ 0 }} }} f([7],0)"
        ))
        .unwrap();
        assert!(!llvm::emit(&program).contains("; dominated-bounds/v1"));
        assert_native_failure(&program, FailureKind::Bounds);
    }
}
