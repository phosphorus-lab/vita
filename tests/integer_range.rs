mod redesign_support;

use redesign_support::{assert_native_failure, assert_program};
use vita::{diagnostic::FailureKind, ir::Program};
use vita::{interpreter, llvm, range, redesign, scalar_abi, scalar_locals};

fn checked(source: &str) -> Program {
    redesign::check(source).unwrap_or_else(|error| panic!("{error}\n{source}"))
}

fn scalar(program: &Program) -> Program {
    let (program, _) = scalar_abi::optimize(program);
    scalar_locals::optimize(&program).0
}

fn raw_function<'a>(program: &Program, module: &'a str, name: &str) -> &'a str {
    let suffix = format!("{name}#scalar-abi");
    let id = program
        .functions
        .iter()
        .position(|function| function.name.rsplit('.').next() == Some(&suffix))
        .expect("by-value function");
    let symbol = format!("@__vita_function_{id}(");
    module
        .split("\ndefine ")
        .find(|body| {
            body.lines()
                .next()
                .is_some_and(|line| line.contains(&symbol))
        })
        .expect("LLVM definition")
        .split("\n}")
        .next()
        .unwrap()
}

#[test]
fn recursive_summaries_remove_bounded_checks_in_different_call_graphs() {
    let original = checked(
        "
        fn total(n: i32) -> i32 {
            ? n <= 0 { return 0; }
            total(n - 1) + n
        }
        fn odd(n: i32) -> i32 {
            ? n <= 0 { return 0; }
            even(n - 1) + 2
        }
        fn even(n: i32) -> i32 {
            ? n <= 0 { return 0; }
            odd(n - 1) + 3
        }
        print(total(6));
        print(odd(6));
        print(even(7));
        ",
    );
    let input = scalar(&original);
    let (output, proofs) = range::optimize(&input, &[], false);
    assert!(range::verify(&input, &output, &proofs, &[], false));
    let before = llvm::emit(&input);
    let after = llvm::emit(&output);
    for name in ["total", "odd", "even"] {
        assert!(raw_function(&input, &before, name).contains("@llvm.sadd.with.overflow.i32("));
        let body = raw_function(&output, &after, name);
        assert!(body.contains("add nsw i32"), "{body}");
        assert!(body.contains("sub nsw i32"), "{body}");
        assert!(!body.contains(".with.overflow.i32("), "{body}");
    }
    assert_program(&original, "21\n15\n18\n");
    assert_program(&output, "21\n15\n18\n");
    assert_eq!(
        interpreter::execute(&original, 10_000),
        interpreter::execute(&output, 10_000)
    );
}

#[test]
fn open_entries_keep_unbounded_checks_and_reject_closed_world_certificates() {
    let input = scalar(&checked(
        "
        fn doubled(n: i32) -> i32 { n * 2 }
        fn bounded(n: i32) -> i32 {
            ? n <= 8 {
                ? n >= 0 { return doubled(n) + 1; }
            }
            0
        }
        print(bounded(7));
        ",
    ));
    let (closed, proofs) = range::optimize(&input, &[], false);
    assert!(!proofs.is_empty());
    assert!(!range::verify(&input, &closed, &proofs, &[], true));
    let (library, _) = range::optimize(&input, &[], true);
    let module = llvm::emit(&library);
    assert!(raw_function(&library, &module, "doubled").contains("@llvm.smul.with.overflow.i32("));
    // The caller can still use a summary for doubled([0, 8]).
    assert!(raw_function(&library, &module, "bounded").contains("add nsw i32"));
    assert_program(&library, "15\n");

    let units: Vec<_> = (0..input.functions.len()).collect();
    assert!(!range::verify(&input, &closed, &proofs, &units, false));
    let (split, _) = range::optimize(&input, &units, false);
    assert!(!raw_function(&split, &llvm::emit(&split), "bounded").contains("add nsw i32"));
}

#[test]
fn other_callers_and_observable_errors_keep_their_checks() {
    let original = checked(
        "
        fn bump(n: i32) -> i32 { n + 1 }
        print(bump(1));
        print(bump({ print(7); 2147483647 }));
        print(99);
        ",
    );
    let input = scalar(&original);
    let (output, _) = range::optimize(&input, &[], false);
    let module = llvm::emit(&output);
    assert!(raw_function(&output, &module, "bump").contains("@llvm.sadd.with.overflow.i32("));
    let expected = interpreter::execute(&original, 10_000);
    assert_eq!(expected.1, "2\n7\n");
    assert_eq!(interpreter::execute(&output, 10_000), expected);
    assert_native_failure(&output, FailureKind::Overflow);
}

#[test]
fn managed_alias_mutations_and_opaque_loop_edges_do_not_narrow_values() {
    let original = checked(
        "
        fn bump(n: i32) -> i32 { n + 1 }
        $n = 0;
        $alias = n;
        &alias = 2147483647;
        * n == 2147483647 {
            print(bump(n));
            break;
        }
        ",
    );
    let input = scalar(&original);
    let (output, _) = range::optimize(&input, &[], false);
    let module = llvm::emit(&output);
    assert!(raw_function(&output, &module, "bump").contains("@llvm.sadd.with.overflow.i32("));
    assert_eq!(
        interpreter::execute(&output, 10_000),
        interpreter::execute(&original, 10_000)
    );
    assert_native_failure(&output, FailureKind::Overflow);
}

#[test]
fn verifier_rejects_forged_sites_and_modified_bodies() {
    let input = scalar(&checked("fn sum(n: i32) -> i32 { n + 1 } print(sum(8));"));
    let (output, proofs) = range::optimize(&input, &[], false);
    assert!(!proofs.is_empty());
    assert!(range::verify(&input, &output, &proofs, &[], false));

    let mut forged = proofs.clone();
    forged[0].site = usize::MAX;
    assert!(!range::verify(&input, &output, &forged, &[], false));
    let mut duplicate = proofs.clone();
    duplicate.push(proofs[0]);
    assert!(!range::verify(&input, &output, &duplicate, &[], false));
    let mut modified = output.clone();
    modified.functions[proofs[0].function]
        .body
        .statements
        .clear();
    assert!(!range::verify(&input, &modified, &proofs, &[], false));
}

#[test]
fn recursion_depth_limit_keeps_unresolved_sums_checked() {
    let input = scalar(&checked(
        "
        fn sum(n: i32) -> i32 {
            ? n <= 0 { return 2147483647; }
            sum(n - 1) + 1
        }
        print(sum(200));
        ",
    ));
    let (output, _) = range::optimize(&input, &[], false);
    let module = llvm::emit(&output);
    let body = raw_function(&output, &module, "sum");
    assert!(body.contains("sub nsw i32"));
    assert!(body.contains("@llvm.sadd.with.overflow.i32("));
}
