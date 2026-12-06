mod redesign_support;

use redesign_support::{assert_native_failure, assert_program};
use vita::diagnostic::FailureKind;
use vita::ir::Program;
use vita::range::guarded::{self, Certificate};
use vita::{interpreter, llvm, range, redesign, scalar_abi, scalar_locals};

fn lower(source: &str) -> (Program, Program) {
    let original = redesign::check(source).unwrap_or_else(|error| panic!("{error}\n{source}"));
    let (raw, _) = scalar_abi::optimize(&original);
    let (raw, _) = scalar_locals::optimize(&raw);
    // Model a callable boundary at each function, as in a standalone library.
    // This keeps the checked baselines even though test callers use literals.
    let (raw, _) = range::optimize(&raw, &[], true);
    (original, raw)
}

fn body(module: &str, function: usize) -> &str {
    let name = format!("@__vita_function_{function}(");
    module
        .split("\ndefine ")
        .find(|definition| {
            definition
                .lines()
                .next()
                .is_some_and(|line| line.contains(&name))
        })
        .expect("LLVM definition")
        .split("\n}")
        .next()
        .unwrap()
}

fn sole_proof(proofs: &[Certificate]) -> &Certificate {
    assert_eq!(proofs.len(), 1, "{proofs:#?}");
    &proofs[0]
}

#[test]
fn jointly_bounds_multiple_arguments_and_dispatches_outside_the_component() {
    let (original, input) = lower(
        "
        fn weighted(count: i64, weight: i64) -> i64 {
            ? count <= 0 { return 0; }
            weighted(count - 1, weight) + weight
        }
        print(weighted({ print(1); 5 }, { print(2); -7 }));
        print(weighted(2, 10000));
        ",
    );
    let (optimized, proofs) = guarded::optimize(&input, &[]);
    let proof = sole_proof(&proofs);
    assert_eq!(proof.bounds.len(), 2);

    let llvm = llvm::emit(&optimized);
    let fast = body(&llvm, proof.first_variant);
    let fallback = body(&llvm, proof.entry);
    let dispatch = body(&llvm, proof.dispatch);
    for (target, native) in [(proof.first_variant, fast), (proof.entry, fallback)] {
        assert!(native.contains(&format!("call i64 @__vita_function_{target}(")));
        assert!(!native.contains(&format!("call i64 @__vita_function_{}(", proof.dispatch)));
        assert!(dispatch.contains(&format!("call i64 @__vita_function_{target}(")));
    }
    assert!(fast.contains("add nsw i64"));
    assert!(fallback.contains("@llvm.sadd.with.overflow.i64("));
    assert!(guarded::verify(&input, &optimized, &[], &proofs));
    assert_program(&original, "1\n2\n-35\n20000\n");
    assert_program(&optimized, "1\n2\n-35\n20000\n");
}

#[test]
fn clones_mutual_recursion_and_preserves_effects_and_failure_on_fallback() {
    let (original, input) = lower(
        "
        fn first(depth: i64, step: i64) -> i64 {
            ? depth <= 0 { return 0; }
            print(11);
            second(depth - 1, step) + step
        }
        fn second(depth: i64, step: i64) -> i64 {
            ? depth <= 0 { return 0; }
            print(22);
            first(depth - 1, step) + step
        }
        print(first(3, 10));
        print(first(2, 9223372036854775807));
        print(99);
        ",
    );
    let (optimized, proofs) = guarded::optimize(&input, &[]);
    let proof = sole_proof(&proofs);
    assert_eq!(proof.component.len(), 2);
    assert_eq!(proof.bounds.len(), 2);
    let llvm = llvm::emit(&optimized);
    let first = proof.first_variant;
    let second = first + 1;
    assert!(body(&llvm, first).contains(&format!("call i64 @__vita_function_{second}(")));
    assert!(body(&llvm, second).contains(&format!("call i64 @__vita_function_{first}(")));
    assert!(body(&llvm, first).contains("add nsw i64"));
    assert!(body(&llvm, second).contains("add nsw i64"));

    let baseline = interpreter::execute(&original, 10_000);
    assert_eq!(baseline.1, "11\n22\n11\n30\n11\n22\n");
    assert_eq!(interpreter::execute(&optimized, 10_000), baseline);
    assert_native_failure(&optimized, FailureKind::Overflow);
}

#[test]
fn validates_guards_components_and_linkage_instead_of_trusting_candidates() {
    let (_, input) = lower(
        "
        fn count(n: i64) -> i64 {
            ? n <= 0 { return 0; }
            count(n - 1) + n
        }
        print(count(2));
        ",
    );
    let (optimized, proofs) = guarded::optimize(&input, &[]);
    let proof = sole_proof(&proofs);
    assert!(guarded::verify(&input, &optimized, &[], &proofs));

    let mut forged = proofs.clone();
    forged[0].bounds[0].high = i128::from(i64::MAX) - 1;
    assert!(!guarded::verify(&input, &optimized, &[], &forged));

    let mut forged = proofs.clone();
    forged[0].component.push(proof.entry);
    assert!(!guarded::verify(&input, &optimized, &[], &forged));

    let mut modified = optimized.clone();
    modified.functions[proof.dispatch].body.statements.clear();
    assert!(!guarded::verify(&input, &modified, &[], &proofs));

    let units: Vec<_> = (0..input.functions.len()).collect();
    assert!(!guarded::verify(&input, &optimized, &units, &proofs));
    assert_eq!(guarded::optimize(&input, &units), (input, Vec::new()));
}

#[test]
fn keeps_groups_whose_arithmetic_cannot_be_improved() {
    let (_, input) = lower(
        "
        fn keep(n: i64) -> i64 {
            ? n <= 0 { return 0; }
            keep(n - 1) / n
        }
        print(keep(3));
        ",
    );
    // n - 1 is already safe and the guarded pass does not speculate on division.
    assert_eq!(guarded::optimize(&input, &[]), (input, Vec::new()));
}

#[test]
fn discovers_ranges_around_existing_comparison_constants() {
    let (original, input) = lower(
        "
        fn ladder(n: i64) -> i64 {
            ? n <= 10000 { return 0; }
            ladder(n - 1) + n
        }
        print(ladder(10003));
        ",
    );
    let (optimized, proofs) = guarded::optimize(&input, &[]);
    let proof = sole_proof(&proofs);
    assert!(
        proof
            .bounds
            .iter()
            .any(|bound| bound.low <= 10003 && 10003 <= bound.high)
    );
    assert_program(&original, "30006\n");
    assert_program(&optimized, "30006\n");
}
