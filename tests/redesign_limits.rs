mod redesign_support;

use redesign_support::assert_output;
use std::fmt::Write;

#[test]
fn expression_nesting_budget_is_local_to_each_function() {
    let mut program = String::from("fn level0(x: i32) -> i32 { x }\n");
    for i in 1..=8 {
        writeln!(
            &mut program,
            "fn level{i}(x: i32) -> i32 {{ 1 + (1 + (1 + level{}(x))) }}",
            i - 1
        )
        .unwrap();
    }
    program.push_str("print(level8(0));");
    assert_output(&program, "24\n");
}

#[test]
fn diagnoses_deep_call_chains_even_when_callees_were_already_checked() {
    let declarations = (0..40)
        .rev()
        .fold("fn f40() { 1 }\n".to_owned(), |mut source, n| {
            writeln!(&mut source, "fn f{n}() {{ f{}() }}", n + 1).unwrap();
            source
        });
    let mut cached_calls = String::new();
    for n in (0..=40).rev() {
        writeln!(&mut cached_calls, "print(f{n}());").unwrap();
    }
    for exercise in ["print(f0());".to_owned(), cached_calls] {
        let source = declarations.clone() + &exercise;
        let error = vita::redesign::check(&source).unwrap_err();
        assert!(error.message.contains("call depth"), "{error}");
    }
}

#[test]
fn logical_operators_short_circuit_effects_and_failures() {
    assert_output(
        "
        fn change(x: i32) { &x += 1; true }
        $count = 0;
        print(false && change(count));
        print(true || change(count));
        print(false && (1 / 0 == 0));
        print(true || (1 / 0 == 0));
        print(true && change(count));
        print(false || change(count));
        print(count);
        ",
        "false\ntrue\nfalse\ntrue\ntrue\ntrue\n2\n",
    );
}

#[test]
fn recursive_calls_preserve_results_and_shared_arguments() {
    assert_output(
        "fn fact(n: i32) { n == 0 ? { 1 }! { n * fact(n - 1) } }
         fn even(n: i32) { n == 0 ? { true }! { odd(n - 1) } }
         fn odd(n: i32) { n == 0 ? { false }! { even(n - 1) } }
         fn walk<T>(value: T, n: i32) {
             n == 0 ? { value }! { value += 1; walk(&value, n - 1) }
         }
         $x = 3;
         print(fact(6)); print(even(7)); print(odd(7));
         print(walk(&x, 4)); print(x);
         walk(10i64, 2)",
        "720\nfalse\ntrue\n7\n7\n12\n",
    );
}

#[test]
fn recursive_signatures_are_checked_independently_of_call_order() {
    let mutual = "fn a(n: i32) { b(n) }
                  fn b(n: i32) { n > 0 ? { a(n - 1) }! { true } }";
    for entry in ["a(3)", "b(3)"] {
        assert_output(&format!("{mutual} {entry}"), "true\n");
    }
    vita::redesign::check("fn spin() { spin() } $x: i64 = spin();").unwrap();
    let error = vita::redesign::check("fn spin() { spin() } spin()").unwrap_err();
    assert!(
        error.message.contains("cannot infer the return type"),
        "{error}"
    );
    let error = vita::redesign::check("fn grow<T>(x: T) -> i32 { grow([x]) } grow(1)").unwrap_err();
    assert!(
        error.message.contains("changes its type specialization"),
        "{error}"
    );
    assert!(
        vita::redesign::check("fn bad(n) { n == 0 ? { true }! { 1 + bad(n - 1) } } bad(1)")
            .is_err()
    );
    let error =
        vita::redesign::check("fn bad(n: i32) -> i32 { n == 0 ? { true }! { bad(n - 1) } } bad(1)")
            .unwrap_err();
    assert!(error.message.contains("expected i32"), "{error}");
}

#[test]
fn recursive_results_use_base_cases_in_blocks_matches_and_helpers() {
    assert_output(
        "fn seed() { 7i64 }
         fn last(n) { n => { 0 => seed(), _ => last(n - 1), } }
         fn fib(n) { n > 1 ? { fib(n - 1) + fib(n - 2) }! { n } }
         fn bump(n, x) { ? n > 0 { &x += 1; bump(n - 1, &x); } }
         fn fact64(n) { ? n == 0 { return 1; } return n * fact64(n - 1); }
         $x = 0; bump(3, &x); print(x); print(fib(8)); print(fact64(4i64));
         $result: i64 = last(3); result",
        "3\n21\n24\n7\n",
    );
}

#[test]
fn recursive_inference_distinguishes_early_returns_from_values_of_nested_arms() {
    assert_output(
        r#"
        fn next(n: i32) {
            $flag = n > 0 ? { return next(n - 1); }! { false };
            $text = flag => { true => "more", false => { return 5000000000i64; } };
            1
        }
        fn width(early: bool) {
            $flag = early ? { return 1; }! { false };
            6000000000i64
        }
        print(next(3)); print(width(true)); width(false)
        "#,
        "5000000000\n1\n6000000000\n",
    );
}

#[test]
fn runaway_recursion_reports_an_interpreter_resource_limit() {
    use vita::interpreter::{self, RuntimeError};
    let program = vita::redesign::check("fn spin() -> i32 { spin() } spin()").unwrap();
    assert!(matches!(
        interpreter::run(&program, 5),
        Err(RuntimeError::FuelExhausted(_))
    ));
    assert!(matches!(
        interpreter::run(&program, 1_000_000),
        Err(RuntimeError::StackExhausted(_))
    ));
}
