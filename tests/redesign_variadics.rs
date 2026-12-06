mod redesign_support;

use redesign_support::{assert_error, assert_output};

#[test]
fn typed_pack_reserves_fixed_arguments_at_both_ends() {
    assert_output(
        r#"
        fn show(head: str, items: i32..., tail: str) {
            print(head);
            * $item:items { print(item); }
            print(tail);
        }
        show("start", 1, 2, "stop");
        show("empty", "done");
        "#,
        "start\n1\n2\nstop\nempty\ndone\n",
    );
}

#[test]
fn mapping_dispatches_on_checked_types_and_can_return_from_callee() {
    assert_output(
        r#"
        fn show(items: str... => {
            String(m) => m,
            Integer(m) | Float(m) => str::format("{}", m),
            _(m) => { return; },
        }, tail: str) {
            * $item:items { print(item); }
            print(tail);
        }
        show("word", 5, 2u32, "tail");
        show(true, "unreached");
        show("empty");
        print("caller");
        "#,
        "word\n5\n2\ntail\nempty\ncaller\n",
    );
}

#[test]
fn invalid_packs_are_rejected() {
    assert_error("fn f(a: i32..., b: i32...) {} f();");
    assert_error("fn f(a: i32..., b: i32) {} f();");
    assert_error("fn f(a: i32...) {} f(true);");
    assert_error("fn f(a: i32... => { Integer(n) | Float(m) => 0 }) {} f(1);");
    assert_error("fn f(a: i32... => { Integer(n) => n }) {} f(true);");
}

#[test]
fn mapping_interleaves_with_argument_effects_and_early_return() {
    assert_output(
        r#"
        fn later(n: i32) {
            print(n);
            n
        }
        fn f(head: str, items: i32... => {
            Integer(n) => { &n += 1; n },
            Boolean(stop) => { return 77; },
        }, tail: i32) -> i32 {
            print(head);
            print(tail);
            items[0]
        }
        $n = 1;
        print(f("head", &n, later(n), later(n)));
        print(n);
        print(f("stop", true, later(900), later(901)));
        "#,
        "2\n3\nhead\n3\n3\n3\n77\n",
    );
}

#[test]
fn a_later_caller_return_preserves_earlier_argument_mapping() {
    assert_output(
        r#"
        fn convert(items: i32... => { Integer(n) => { &n += 1; n } }) {
            print("callee body");
        }
        fn caller(value: i32) -> i32 {
            convert(&value, { return value; });
        }
        $n = 40;
        print(caller(&n));
        print(n);
        "#,
        "41\n41\n",
    );
}

#[test]
fn a_conditional_mapping_return_yields_the_callee_result() {
    assert_output(
        r#"
        fn first(items: i32... => {
            i32(n) => n < 0 ? { return 88; }! { n * 2 },
        }) -> i32 {
            items[0]
        }
        print(first(4, 5));
        print(first(-1, { print("late"); 5 }));
        "#,
        "8\n88\n",
    );
}

#[test]
fn a_method_mapper_uses_the_captured_receiver_and_writes_it_back() {
    assert_output(
        r#"
        struct Counter { n: i32 }
        impl Counter {
            fn make() { .{ n = 1 } }
            fn update(items: i32... => {
                i32(x) => { .n += x; .n },
            }) -> i32 {
                items[0] * 10 + items[1]
            }
        }
        fn later(n: i32) { print(n); n }
        $c = Counter::make();
        print(c.update(2, later(c.n)));
        print(c.n);
        "#,
        "1\n34\n4\n",
    );
}

#[test]
fn mapped_pack_can_call_the_same_specialization_recursively() {
    assert_output(
        r#"
        fn sum(n: i32, xs: i32... => { Integer(x) => x + 1 }) {
            n == 0 ? { 0 }! { xs[0] + sum(n - 1, 2) }
        }
        print(sum(3, 2));
        "#,
        "9\n",
    );
}

#[test]
fn recursive_mapping_expressions_can_use_the_same_specialization() {
    assert_output(
        r#"
        fn steps(n: i32, xs: i32... => {
            Integer(x) => n == 0 ? { x }! { steps(n - 1, x) + 1 },
        }) -> i32 {
            xs[0]
        }
        print(steps(4, 0));
        "#,
        "4\n",
    );
}

#[test]
fn a_conditional_mapper_return_can_skip_the_callers_returning_argument() {
    assert_output(
        "
        fn convert(stop: bool, items: i32... => {
            Integer(n) => stop ? { return; }! { n },
        }) {}
        fn caller(stop: bool) -> i32 {
            convert(stop, 1, { return 10; });
            20
        }
        print(caller(true));
        print(caller(false));
        ",
        "20\n10\n",
    );
}

#[test]
fn a_mapping_arm_can_recurse_through_another_function_body() {
    assert_output(
        r#"
        fn steps(n: i32, xs: i32... => {
            Integer(x) => n == 0 ? { x }! { bridge(n - 1, x) + 1 },
        }) -> i32 {
            xs[0]
        }
        fn bridge(n: i32, x: i32) -> i32 {
            steps(n, x)
        }
        print(steps(4, 0));
        "#,
        "4\n",
    );
}

#[test]
fn mutually_recursive_mapping_arms_infer_their_function_results() {
    assert_output(
        r#"
        fn left(n: i32, xs: i32... => {
            Integer(x) => n == 0 ? { x }! { right(n - 1, x) + 1 },
        }) {
            xs[0]
        }
        fn right(n: i32, xs: i32... => {
            Integer(x) => n == 0 ? { x }! { left(n - 1, x) + 1 },
        }) {
            xs[0]
        }
        print(left(5, 3));
        "#,
        "8\n",
    );
}

#[test]
fn recursive_conversions_still_require_an_inferable_result() {
    let failure = vita::redesign::check(
        r#"
        fn first(xs: i32... => { Integer(x) => x }) { second(xs[0]) }
        fn second(x: i32) { first(x) }
        first(1);
        "#,
    )
    .unwrap_err();
    assert!(failure.to_string().contains("cannot infer the return type"));
}

#[test]
fn recursive_mapper_can_call_with_a_later_returning_argument() {
    assert_output(
        r#"
        fn fold(n: i32, xs: i32... => {
            Integer(x) => n == 0 ? { x }! { fold(n - 1, x, { return 77; }) },
        }) -> i32 {
            xs[0]
        }
        print(fold(2, 4));
        "#,
        "77\n",
    );
}

#[test]
fn caller_result_context_can_resolve_a_recursive_mapper_abi() {
    let program = vita::redesign::check(
        r#"
        fn recurse(xs: i32... => { str(text) => 1 }) {
            recurse("again")
        }
        $result: i32 = recurse("first");
        "#,
    )
    .unwrap();
    assert!(
        program
            .functions
            .iter()
            .any(|function| function.name == "recurse#mapper.0")
    );
}
