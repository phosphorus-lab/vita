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
        fn passthrough($i32[1000000][1000000] grid) {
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
    let source = format!("fn main() {{ $i32[4097] a = [{values}]; a[4096] }}");
    let program = vita::redesign::check(&source).unwrap();
    let (value, output) = vita::interpreter::execute(&program, 50_000);
    assert_eq!(value.unwrap().to_string(), "2");
    assert_eq!(output, "");
}

#[test]
fn match_statements_can_terminate_the_surrounding_function() {
    assert_output(
        r#"
        fn choose($bool choice) -> i32 {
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
