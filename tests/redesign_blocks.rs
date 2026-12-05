mod redesign_support;

use redesign_support::{assert_output, assert_program};

#[test]
fn value_blocks_yield_aliases_and_allow_loop_local_control() {
    assert_output(
        r#"
        fn main() {
            $item = 4;
            $alias = {
                $tally = 0;
                * {
                    tally += 1;
                    ? tally == 3 { break; }
                }
                &item += tally;
                item
            };
            &alias += 1;
            item
        }
        "#,
        "8\n",
    );
}

#[test]
fn large_array_types_do_not_materialize_unreachable_placeholders() {
    let source = r#"
        fn passthrough(grid: i32[1000000][1000000]) {
            { grid }
        }
        fn main() { 7 }
    "#;
    let program = vita::redesign::check(source).unwrap();
    let llvm = vita::llvm::emit(&program);
    assert!(!llvm.contains("call ptr @__vita_array_new("));
    assert_program(&program, "7\n");
}

#[test]
fn accepts_array_literals_larger_than_the_previous_frontend_limit() {
    let values = vec!["2"; 4097].join(",");
    let source = format!("fn main() {{ $a: i32[4097] = [{values}]; a[4096] }}");
    let program = vita::redesign::check(&source).unwrap();
    let (value, output) = vita::interpreter::execute(&program, 50_000);
    assert_eq!(value.unwrap().to_string(), "2");
    assert_eq!(output, "");
}

#[test]
fn match_statements_can_terminate_the_surrounding_function() {
    assert_output(
        r#"
        fn choose(choice: bool) -> i32 {
            choice => {
                true => { return 2; },
                false => { return 5; },
            };
        }
        fn main() { choose(true) + choose(false) }
        "#,
        "7\n",
    );
}

#[test]
fn conditional_value_blocks_can_return_or_yield() {
    assert_output(
        r#"
        fn mixed(early: bool) -> i32 {
            $n = early ? { return 6; }! { 10 };
            n + 1
        }
        fn all_return(first: bool) {
            $unused: i32 = first ? { return 12; }! { return 15; };
        }
        fn main() {
            print(mixed(true)); print(mixed(false));
            print(all_return(true)); all_return(false)
        }
        "#,
        "6\n11\n12\n15\n",
    );
}

#[test]
fn match_value_arms_can_return_or_yield() {
    assert_output(
        r#"
        enum Choice { Found(i32), Missing }
        fn mixed(choice: Choice) -> i32 {
            $n = choice => { Choice::Found(x) => { return x; }, Choice::Missing => 14 };
            n + 1
        }
        fn all_return(choice: Choice) {
            $unused: i32 = choice => {
                Choice::Found(x) => { return x + 1; },
                Choice::Missing => { return 19; },
            };
        }
        print(mixed(Choice::Found(8))); print(mixed(Choice::Missing));
        print(all_return(Choice::Found(8))); all_return(Choice::Missing)
        "#,
        "8\n15\n9\n19\n",
    );
}

#[test]
fn returns_in_call_arguments_skip_later_arguments_and_the_call() {
    assert_output(
        r#"
        fn mark(n: i32) { print(n); n }
        fn combine(a: i32, b: i32, c: i32) { print(99); a + b + c }
        fn run(early: bool) -> i32 {
            combine(mark(1), early ? { return mark(2); }! { mark(3) }, mark(4))
        }
        print(run(true)); run(false)
        "#,
        "1\n2\n2\n1\n3\n4\n99\n8\n",
    );
}

#[test]
fn returns_from_closures_and_methods_keep_their_own_call_boundaries() {
    assert_output(
        r#"
        struct Counter { n: i32 }
        impl Counter {
            fn next(early: bool) -> i32 {
                $n = early ? { .n += 1; return .n; }! { 10 };
                n
            }
        }
        $counter: Counter = .{ n = 3 };
        $step = 2;
        $add = |early: bool| { $n = early ? { return step; }! { 5 }; n + step };
        print(add(true)); print(add(false));
        print(counter.next(true)); print(counter.n);
        counter.next(false)
        "#,
        "2\n7\n4\n4\n10\n",
    );
}

#[test]
fn a_unit_return_skips_the_rest_of_an_enclosing_expression() {
    assert_output(
        r#"
        fn run(early: bool) {
            $n = early ? { return; }! { 4 };
            print(n);
        }
        run(true); run(false); print(6);
        "#,
        "4\n6\n",
    );
}

#[test]
fn rejects_invalid_return_and_fallthrough_types_in_value_blocks() {
    use redesign_support::assert_error;

    assert_error("fn main() -> i32 { $n = true ? { return false; }! { 3 }; n }");
    assert_error("fn main() -> i32 { $n = true ? { return; }! { 3 }; n }");
    assert_error("fn main() -> i32 { $n = true ? { 1 }! { false }; n }");
}

#[test]
fn a_return_can_transfer_a_block_local_without_overwriting_the_assignment_target() {
    assert_output(
        r#"
        fn choose(target: i32, early: bool) {
            &target = early ? {
                $payload = [5, 6];
                return payload;
            }! { 9 };
            [target, 10]
        }
        $target = 2;
        $early = choose(target, true);
        print(early[0]); print(early[1]); print(target);
        $later = choose(target, false);
        print(later[0]); print(later[1]); target
        "#,
        "5\n6\n2\n9\n10\n9\n",
    );
}

#[test]
fn a_returning_argument_skips_specialization_and_later_effects() {
    assert_output(
        r#"
        struct Counter { n: i32 }
        impl Counter {
            fn finish(first, unknown, last) { print(.n); }
        }
        fn log(n) { print(n); n }
        fn unused(first, unknown, last) { print(100); }
        fn direct() -> i32 {
            unused(log(1), { print(2); return 5; }, log(3));
        }
        fn projected() -> i32 {
            $rows: Counter[1] = [.{ n = 100 }];
            rows[log(0usize)].finish(log(6), { print(7); return 9; }, log(8));
        }
        print(direct()); projected()
        "#,
        "1\n2\n5\n0\n6\n7\n9\n",
    );
}

#[test]
fn returning_match_arms_do_not_constrain_generic_values_yielded_by_other_arms() {
    assert_output(
        r#"
        fn choose(n: i32) {
            $result = n => { 0 => { return 4; }, 1 => Result::Ok(3), _ => Result::Err("bad") };
            result => { Result::Ok(value) => value, Result::Err(error) => { print(error); 5 } }
        }
        print(choose(0)); print(choose(1)); choose(2)
        "#,
        "4\n3\nbad\n5\n",
    );
}
