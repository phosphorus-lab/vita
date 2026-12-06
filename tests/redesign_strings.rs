mod redesign_support;

use redesign_support::assert_program;

#[test]
fn selects_frame_backing_and_owns_strings_that_escape() {
    let source = r#"
        fn local() {
            $message = "local-only";
            print(message);
        }
        fn make() -> str { "a returned phrase" }
        fn replace(message: str) {
            &message = "escaped through a parameter";
        }
        fn main() {
            local();
            $message = make();
            $alias = message;
            print(message);
            print(alias == "a returned phrase");
            replace(message);
            print(alias);
            print(alias == "a returned phrase");
            alias
        }
    "#;
    let program = vita::redesign::check(source).unwrap();
    let llvm = vita::llvm::emit(&program);
    assert!(llvm.contains("%text.slot.0 = alloca [11 x i8]"));
    assert!(llvm.contains("call i128 @__vita_text_copy"));
    assert_program(
        &program,
        "local-only\na returned phrase\ntrue\nescaped through a parameter\nfalse\nescaped through a parameter\n",
    );
}

#[test]
fn returning_an_array_keeps_heap_text_alive_through_detach_and_slice() {
    let source = r#"
        fn make() { ["hello", "โลก"] }
        fn main() {
            $a = make();
            $b = a[0..2];
            $saved = a[0];
            b[0] = "detached";
            &a[1] = "shared";
            print(saved);
            print(b[0]);
            b[1]
        }
    "#;
    let program = vita::redesign::check(source).unwrap();
    assert_program(&program, "hello\ndetached\nshared\n");
}

#[test]
fn direct_slice_consumers_borrow_the_checked_source_range() {
    let program = vita::redesign::check(
        r#"
        fn consume(text: str, from: usize, to: usize) -> bool {
            text.slice(from, to) == "é"
        }
        fn materialize(text: str, from: usize, to: usize) -> str {
            text.slice(from, to)
        }
        fn main() {
            print(consume("aéz", 1, 3));
            materialize("aéz", 1, 3)
        }
        "#,
    )
    .unwrap();
    let llvm = vita::llvm::emit(&program);
    assert_eq!(
        llvm.matches("call i128 @__vita_text_slice_owned(").count(),
        2
    );
    assert_program(&program, "true\né\n");
}
