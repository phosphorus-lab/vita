mod redesign_support;

use redesign_support::{assert_native_failure, assert_program};
use vita::diagnostic::FailureKind;
use vita::ir::{Function, Program, Scalar, Statement, Type};
use vita::{interpreter, llvm, redesign, scalar_abi};

fn checked(source: &str) -> Program {
    redesign::check(source).unwrap_or_else(|error| panic!("{error}\n{source}"))
}

fn function_id(program: &Program, name: &str) -> usize {
    program
        .functions
        .iter()
        .position(|function| function.name.rsplit('.').next() == Some(name))
        .unwrap_or_else(|| panic!("missing {name}"))
}

fn variant_id(optimized: &Program, original: &Program, source: usize) -> usize {
    let name = format!("{}#scalar-abi", original.functions[source].name);
    optimized
        .functions
        .iter()
        .position(|function| function.name == name)
        .unwrap_or_else(|| panic!("missing raw entry for {name}"))
}

fn signature(function: &Function) -> (Vec<Type>, Type) {
    (
        function
            .parameters
            .iter()
            .map(|&local| function.locals[local].ty.clone())
            .collect(),
        function.result.clone(),
    )
}

fn native_function(module: &str, function: usize) -> &str {
    let symbol = format!("@__vita_function_{function}(");
    let definition = module
        .match_indices("define ")
        .find_map(|(start, _)| {
            let rest = &module[start..];
            rest.lines()
                .next()
                .unwrap()
                .contains(&symbol)
                .then_some(rest)
        })
        .expect("LLVM definition");
    definition.split("\n}").next().unwrap()
}

#[test]
fn direct_recursion_and_mutual_recursion_preserve_results_without_scalar_boxes() {
    let original = checked(
        "
        fn count(n: i32) -> i32 {
            ? n == 0 { return 0; }
            1 + count(n - 1)
        }
        fn even(n: i32) -> bool {
            ? n == 0 { return true; }
            odd(n - 1)
        }
        fn odd(n: i32) -> bool {
            ? n == 0 { return false; }
            even(n - 1)
        }
        print(count(7));
        print(even(6));
        print(odd(6));
        ",
    );
    let (optimized, certificates) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &certificates).is_ok());

    let count = function_id(&original, "count");
    let mut parity = vec![
        function_id(&original, "even"),
        function_id(&original, "odd"),
    ];
    parity.sort_unstable();
    let certificate_for = |source| {
        certificates
            .iter()
            .find(|proof| proof.source == source)
            .unwrap()
    };
    assert_eq!(certificate_for(count).component, [count]);
    for &source in &parity {
        assert_eq!(certificate_for(source).component, parity);
    }
    let mut forged = certificates.clone();
    let member = forged
        .iter_mut()
        .find(|proof| proof.source == parity[0])
        .unwrap();
    member.component.pop();
    assert!(scalar_abi::verify(&original, &optimized, &forged).is_err());

    let integer = Type::Scalar(Scalar::parse("i32").unwrap());
    let original_llvm = llvm::emit(&original);
    let optimized_llvm = llvm::emit(&optimized);
    for (name, result, width) in [
        ("count", integer.clone(), 32),
        ("even", Type::Scalar(Scalar::Bool), 1),
        ("odd", Type::Scalar(Scalar::Bool), 1),
    ] {
        let source = function_id(&original, name);
        let variant = variant_id(&optimized, &original, source);
        assert_eq!(
            signature(&optimized.functions[variant]),
            (vec![integer.clone()], result)
        );
        let before = native_function(&original_llvm, source);
        let after = native_function(&optimized_llvm, variant);
        assert!(before.contains("call ptr @__vita_cell_new"));
        assert!(!after.contains("call ptr @__vita_cell_new"));
        assert!(
            after
                .lines()
                .next()
                .unwrap()
                .contains(&format!(" i{width} @"))
        );
        assert!(after.contains("@llvm.ssub.with.overflow.i32"));
    }
    assert_program(&original, "7\ntrue\nfalse\n");
    assert_program(&optimized, "7\ntrue\nfalse\n");
}

#[test]
fn float_and_bool_leaf_calls_preserve_raw_bit_patterns() {
    let original = checked(
        "
        fn reciprocal(n: f64) -> f64 { 1.0 / n }
        fn flip(flag: bool) -> bool { !flag }
        print(reciprocal(-0.0f64));
        print(reciprocal(4.0f64));
        print(flip(false));
        ",
    );
    let (optimized, certificates) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &certificates).is_ok());
    for (name, scalar) in [("reciprocal", Scalar::Float(64)), ("flip", Scalar::Bool)] {
        let id = function_id(&original, name);
        let variant = variant_id(&optimized, &original, id);
        let ty = Type::Scalar(scalar);
        assert_eq!(
            signature(&optimized.functions[variant]),
            (vec![ty.clone()], ty)
        );
    }
    let (_, expected) = interpreter::execute(&original, 10_000);
    assert_eq!(expected, "-inf\n2.5000000000000000e-01\ntrue\n");
    assert_program(&original, &expected);
    assert_program(&optimized, &expected);
}

#[test]
fn unit_leaves_can_receive_scalar_arguments_without_boxes() {
    let original = checked(
        "
        fn tick(n: i32) { print(n); }
        tick({ print(1); 15 });
        ",
    );
    let (optimized, certificates) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &certificates).is_ok());
    let tick = function_id(&original, "tick");
    let variant = variant_id(&optimized, &original, tick);
    let ty = Type::Scalar(Scalar::parse("i32").unwrap());
    assert_eq!(
        signature(&optimized.functions[variant]),
        (vec![ty], Type::Unit)
    );
    let native = llvm::emit(&optimized);
    let main = native_function(&native, optimized.entry);
    assert!(main.contains(&format!("call void @__vita_function_{variant}(")));
    assert_program(&original, "1\n15\n");
    assert_program(&optimized, "1\n15\n");
}

#[test]
fn shared_aliases_and_mixed_scalar_array_calls_keep_observable_values() {
    let original = checked(
        "
        fn alias(cell: i32) -> i32 { cell }
        fn change(cell: i32) { &cell += 2; }
        fn sample(values: i32[], count: i32) -> i32 { values[0] + count }
        fn shift(value: i32) -> i32 { value + 3 }
        fn bump(values: i32[], n: i32) -> i32 { &values[0] += 1; n }
        $source = 5;
        $alias = alias(source);
        change(&alias);
        $values: i32[] = [source, 31];
        print(sample(values, shift(4)));
        print(source);
        print(alias);
        $base = 10;
        $array: i32[] = [base];
        print(bump(array, 7));
        print(bump(array, base));
        print(base);
        ",
    );
    let (optimized, certificates) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &certificates).is_ok());
    for name in ["alias", "change"] {
        let id = function_id(&original, name);
        assert_eq!(
            signature(&optimized.functions[id]),
            signature(&original.functions[id])
        );
    }
    let bump = function_id(&original, "bump");
    let raw = variant_id(&optimized, &original, bump);
    let mut forged = certificates.clone();
    let proof = forged
        .iter_mut()
        .find(|proof| proof.source == bump)
        .unwrap();
    assert_eq!(proof.scalar_parameters, [false, true]);
    proof.scalar_parameters[0] = true;
    assert!(scalar_abi::verify(&original, &optimized, &forged).is_err());

    let (parameters, result) = signature(&optimized.functions[raw]);
    assert_eq!(parameters[0], signature(&original.functions[bump]).0[0]);
    assert!(matches!(parameters[1], Type::Scalar(_)));
    assert!(matches!(result, Type::Scalar(_)));
    let native = llvm::emit(&optimized);
    let main = native_function(&native, optimized.entry);
    assert!(main.contains(&format!("call i32 @__vita_function_{raw}(")));
    assert!(main.contains(&format!("call {{ ptr, i1 }} @__vita_function_{bump}(")));
    assert_program(&original, "14\n7\n7\n7\n12\n12\n");
    assert_program(&optimized, "14\n7\n7\n7\n12\n12\n");
}

#[test]
fn later_arguments_can_write_aliases_of_earlier_arguments() {
    let original = checked(
        "
        fn difference(left: i32, right: i32) -> i32 { left - right }
        fn sum(a: i32, b: i32) -> i32 { a += 2; a + b }
        fn choose(skip: bool, value: i32) -> i32 {
            difference(value, { print(30); ? skip { return 7; } print(31); 3 })
        }
        $value = 10;
        print(difference(value, { print(value); &value += 4; 1 }));
        print(value);
        $copy = value;
        print(difference(copy, { print(copy); copy += 4; 1 }));
        print(copy);
        print(value);
        print(sum(value, value));
        print(value);
        print(choose(true, &value));
        print(choose(false, &value));
        ",
    );
    let (optimized, certificates) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &certificates).is_ok());
    let difference = function_id(&original, "difference");
    let variant = variant_id(&optimized, &original, difference);
    let native = llvm::emit(&optimized);
    let main = native_function(&native, optimized.entry);
    assert_eq!(
        main.matches(&format!("call i32 @__vita_function_{variant}("))
            .count(),
        2
    );
    let choose = function_id(&original, "choose");
    let choose_body = native_function(&native, choose);
    assert!(choose_body.contains(&format!("call i32 @__vita_function_{variant}(")));
    assert!(main.contains(&format!("call {{ ptr, i1 }} @__vita_function_{choose}(")));
    assert_program(
        &original,
        "10\n13\n14\n14\n13\n18\n14\n30\n14\n30\n7\n30\n31\n11\n",
    );
    assert_program(
        &optimized,
        "10\n13\n14\n14\n13\n18\n14\n30\n14\n30\n7\n30\n31\n11\n",
    );
}

#[test]
fn reboxed_fresh_returns_stay_distinct_and_borrowed_returns_keep_identity() {
    let original = checked(
        "
        #stdlib::mem;
        fn fresh(x: i32) -> i32 { x + 0 }
        fn keep(x: i32, remaining: i32) -> i32 {
            ? remaining == 0 { return x; }
            keep(x, remaining - 1)
        }
        $source = 8;
        $first = fresh(source);
        $second = fresh(source);
        $alias = keep(source, 2);
        print(mem::same(first, second));
        print(mem::same(source, first));
        print(mem::same(source, alias));
        ",
    );
    let (optimized, certificates) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &certificates).is_ok());
    let fresh = function_id(&original, "fresh");
    let raw = variant_id(&optimized, &original, fresh);
    let keep = function_id(&original, "keep");
    let native = llvm::emit(&optimized);
    let main = native_function(&native, optimized.entry);
    assert_eq!(
        main.matches(&format!("call i32 @__vita_function_{raw}("))
            .count(),
        2
    );
    let managed_call = ["call { ptr, i1 } @__vita_function_", &keep.to_string(), "("].concat();
    assert!(main.contains(&managed_call));
    assert_program(&original, "false\nfalse\ntrue\n");
    assert_program(&optimized, "false\nfalse\ntrue\n");
}

#[test]
fn raw_calls_keep_checked_failure_locations_and_argument_effects() {
    let original = checked(
        "
        fn add(left: i32, right: i32) -> i32 { left + right }
        print(add({ print(1); 2147483647 }, { print(2); 1 }));
        print(99);
        ",
    );
    let (optimized, certificates) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &certificates).is_ok());
    let add = function_id(&original, "add");
    let variant = variant_id(&optimized, &original, add);
    assert!(matches!(
        optimized.functions[variant].result,
        Type::Scalar(_)
    ));
    let original_result = interpreter::execute(&original, 10_000);
    assert_eq!(original_result.1, "1\n2\n");
    assert_eq!(interpreter::execute(&optimized, 10_000), original_result);
    assert_native_failure(&original, FailureKind::Overflow);
    assert_native_failure(&optimized, FailureKind::Overflow);
}

#[test]
fn scalar_inputs_can_feed_managed_results_without_replacing_escaping_cells() {
    let original = checked(
        "
        #stdlib::mem;
        fn pair(x: i32) { [x + 0, x + 1] }
        fn alias(x: i32) { [x] }
        $source = 10;
        $fresh = pair(source);
        $borrowed = alias(source);
        print(fresh[0]);
        print(fresh[1]);
        print(mem::same(source, borrowed[0]));
        &borrowed[0] += 1;
        print(source);
        print(fresh[0]);
        ",
    );
    let (optimized, certificates) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &certificates).is_ok());
    let pair = function_id(&original, "pair");
    let raw = variant_id(&optimized, &original, pair);
    let (parameters, result) = signature(&optimized.functions[raw]);
    assert_eq!(parameters, [Type::Scalar(Scalar::parse("i32").unwrap())]);
    assert_eq!(result, original.functions[pair].result);
    let alias = function_id(&original, "alias");
    assert!(!certificates.iter().any(|proof| proof.source == alias));
    let native = llvm::emit(&optimized);
    let main = native_function(&native, optimized.entry);
    assert!(main.contains(&format!("call {{ ptr, i1 }} @__vita_function_{raw}(")));
    assert_program(&original, "10\n11\ntrue\n11\n10\n");
    assert_program(&optimized, "10\n11\ntrue\n11\n10\n");
}

#[test]
fn opaque_thread_dispatch_keeps_the_managed_worker_entry_point() {
    let original = checked(
        "
        #stdlib::thread;
        fn worker(n: i64) -> i64 { n + 1 }
        $result = thread::parallel(worker, 1, 4);
        print(result[0]);
        print(result[1]);
        print(worker(6));
        ",
    );
    let (optimized, certificates) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &certificates).is_ok());
    let worker = function_id(&original, "worker");
    let raw = variant_id(&optimized, &original, worker);
    let native = llvm::emit(&optimized);
    let main = native_function(&native, optimized.entry);
    assert!(main.contains(&format!(
        "call ptr @__vita_thread_group(ptr @__vita_function_{worker},"
    )));
    assert!(main.contains(&format!("call i64 @__vita_function_{raw}(")));
    assert_program(&original, "2\n5\n7\n");
    assert_program(&optimized, "2\n5\n7\n");
}

#[test]
fn verifier_rejects_forged_components_and_modified_candidate_bodies() {
    let original = checked("fn shift(x: i32) -> i32 { x + 1 } print(shift(8));");
    let (optimized, certificates) = scalar_abi::optimize(&original);
    let shift = function_id(&original, "shift");
    let component = certificates
        .iter()
        .position(|proof| proof.source == shift)
        .expect("shift certificate");
    assert!(scalar_abi::verify(&original, &optimized, &certificates).is_ok());

    let mut units = vec![0; original.functions.len()];
    units[shift] = 1;
    let (partitioned, partition_proofs) =
        scalar_abi::optimize_in_units(&original, |_| true, &units);
    assert!(
        scalar_abi::verify_in_units(&original, &partitioned, &partition_proofs, &units).is_ok()
    );
    assert!(scalar_abi::verify_in_units(&original, &optimized, &certificates, &units).is_err());
    let native = llvm::emit(&partitioned);
    let main = native_function(&native, partitioned.entry);
    assert!(main.contains(&format!("call {{ ptr, i1 }} @__vita_function_{shift}(")));

    let mut forged = certificates.clone();
    forged[component].component.push(usize::MAX);
    assert!(scalar_abi::verify(&original, &optimized, &forged).is_err());
    let mut forged = certificates.clone();
    forged[component].component.push(shift);
    assert!(scalar_abi::verify(&original, &optimized, &forged).is_err());
    let mut missing = certificates.clone();
    missing.remove(component);
    assert!(scalar_abi::verify(&original, &optimized, &missing).is_err());

    let mut forged_body = optimized.clone();
    let variant = variant_id(&optimized, &original, shift);
    let value = forged_body.functions[variant]
        .body
        .statements
        .iter_mut()
        .find_map(|statement| match statement {
            Statement::Return(value) => Some(value),
            _ => None,
        })
        .expect("shift return");
    value.span.column += 1;
    assert!(scalar_abi::verify(&original, &forged_body, &certificates).is_err());

    let shared =
        checked("fn shift(x: i32) -> i32 { &x += 1; x } $source = 8; print(shift(&source));");
    assert!(scalar_abi::verify(&shared, &optimized, &certificates).is_err());
}

#[test]
fn unused_closure_environments_enable_scalar_call_edges() {
    let original = checked(
        r#"
        #stdlib::mem;
        $difference = |left: i32, right: i32| left - right;
        $id = |x: i32| x;
        $value = 10;
        $capture = |x: i32| x + value;
        print(difference(value, { &value += 4; 1 }));
        print(capture(2));
        $alias = id(value);
        print(mem::same(value, alias));
        "#,
    );
    let (optimized, proofs) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &proofs).is_ok());
    let native = llvm::emit(&optimized);
    let main = native_function(&native, optimized.entry);
    let closure_proofs: Vec<_> = proofs
        .iter()
        .filter(|proof| original.functions[proof.source].receiver)
        .collect();
    assert_eq!(closure_proofs.len(), 2);
    let difference = closure_proofs[0];
    assert!(difference.erased_receiver);
    assert_eq!(difference.scalar_parameters, [true, true]);
    assert!(!optimized.functions[difference.variant].receiver);
    assert!(main.contains(&format!(
        "call i32 @__vita_function_{}(",
        difference.variant
    )));
    let identity = closure_proofs[1];
    assert_eq!(identity.scalar_parameters, [true]);
    assert!(main.contains(&format!(
        "call {{ {{ ptr, i1 }}, {{ ptr, i1 }} }} @__vita_function_{}(",
        identity.source
    )));

    let mut forged_proofs = proofs.clone();
    forged_proofs
        .iter_mut()
        .find(|proof| proof.source == difference.source)
        .unwrap()
        .erased_receiver = false;
    assert!(scalar_abi::verify(&original, &optimized, &forged_proofs).is_err());
    let mut forged = optimized.clone();
    forged.functions[difference.variant].receiver = true;
    assert!(scalar_abi::verify(&original, &forged, &proofs).is_err());
    assert_program(&original, "13\n16\ntrue\n");
    assert_program(&optimized, "13\n16\ntrue\n");
}

#[test]
fn mapped_fold_feeds_packed_elements_directly_to_scalar_closures() {
    let original = checked(
        r#"
        #stdlib::{iter, mem};
        $count: usize = 4;
        $values = [3; count];
        $multiply = |x: i32| x * 2;
        $combine = |acc: i32, item: i32| acc * 5 + item;
        $mapped = iter::map(values, multiply);
        print(mapped.fold(0, combine));
        $empty = iter::map(values[0..0], multiply);
        $initial = 19;
        print(mem::same(initial, empty.fold(initial, combine)));
        "#,
    );
    let (optimized, proofs) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &proofs).is_ok());
    assert_eq!(
        proofs.iter().filter(|proof| proof.erased_receiver).count(),
        2
    );
    let fold = original
        .functions
        .iter()
        .position(|function| function.name.ends_with("Map:fold"))
        .unwrap();
    let accumulator = optimized.functions[fold]
        .locals
        .iter()
        .position(|local| local.name == "#scalar recurrence value")
        .expect("fresh recurrence is carried by value");
    let mut forged = optimized.clone();
    forged.functions[fold].locals[accumulator].ty = Type::Unit;
    assert!(scalar_abi::verify(&original, &forged, &proofs).is_err());
    let (optimized, locals) = vita::scalar_locals::optimize(&optimized);
    assert!(locals.iter().any(|proof| proof.function == fold));
    let native = llvm::emit(&optimized);
    assert!(native_function(&native, fold).contains("call i32 @__vita_array_read_i32("));
    assert_program(&original, "936\ntrue\n");
    assert_program(&optimized, "936\ntrue\n");
}

#[test]
fn mapped_recurrence_reads_initial_after_transform_and_preserves_aliasing_returns() {
    let original = checked(
        r#"
        #stdlib::{iter, mem};
        $initial: i32 = 19;
        $transform = |item: i32| {
            &initial += 1;
            print(initial);
            item
        };
        $mapped = iter::map([3, 3], transform);
        print(mapped.fold(initial, |acc: i32, item: i32| {
            print(acc);
            acc + item
        }));
        print(mem::same(initial, mapped.fold(initial, |acc: i32, item: i32| acc)));
        "#,
    );
    let (optimized, proofs) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &proofs).is_ok());
    let folds: Vec<_> = optimized
        .functions
        .iter()
        .filter(|function| function.name.ends_with("Map:fold"))
        .collect();
    assert_eq!(folds.len(), 2);
    assert_eq!(
        folds
            .iter()
            .filter(|fold| fold
                .locals
                .iter()
                .any(|slot| slot.name == "#scalar recurrence value"))
            .count(),
        1
    );
    let expected = "20\n20\n21\n23\n26\n22\n23\ntrue\n";
    assert_program(&original, expected);
    assert_program(&optimized, expected);
}

#[test]
fn mapped_recurrence_preserves_effects_and_span_on_later_iteration_failure() {
    let original = checked(
        r#"
        #stdlib::iter;
        $mapped = iter::map([3, 3, 3], |item: i32| {
            print(item);
            item + 0
        });
        print(mapped.fold(2147483640, |acc: i32, item: i32| {
            print(acc);
            acc + item
        }));
        "#,
    );
    let (optimized, proofs) = scalar_abi::optimize(&original);
    assert!(scalar_abi::verify(&original, &optimized, &proofs).is_ok());
    let (original_error, original_output) = interpreter::execute(&original, 10000);
    let (optimized_error, optimized_output) = interpreter::execute(&optimized, 10000);
    assert_eq!(original_error.unwrap_err(), optimized_error.unwrap_err());
    assert_eq!(original_output, optimized_output);
    assert_native_failure(&original, FailureKind::Overflow);
    assert_native_failure(&optimized, FailureKind::Overflow);
}

#[test]
fn managed_numeric_rows_allow_disjoint_scalar_arguments_at_the_call_site() {
    let original = checked(
        r#"
        fn pick(data: f64[][], offset: usize) -> f64 {
            &data[0][0] += 1.0;
            data[0][offset] + 0.0
        }
        $input: f64[1][2] = [[2.5, 9.0]];
        $offset: usize = 0;
        print(pick(input, offset) == 3.5);
        print(input[0][0] == 3.5);
    "#,
    );
    let (optimized, certificates) = scalar_abi::optimize(&original);
    scalar_abi::verify(&original, &optimized, &certificates).unwrap();
    let id = function_id(&original, "pick");
    let variant = variant_id(&optimized, &original, id);
    let ir = llvm::emit(&optimized);
    assert!(
        native_function(&ir, optimized.entry)
            .contains(&format!("call i64 @__vita_function_{variant}("))
    );
    assert_program(&original, "true\ntrue\n");
    assert_program(&optimized, "true\ntrue\n");
}
