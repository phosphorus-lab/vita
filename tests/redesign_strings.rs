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

#[test]
fn byte_consumers_keep_checked_slice_ranges_unboxed() {
    let program = vita::redesign::check(
        r#"
        fn consume(text: str, from: usize, to: usize, index: usize) -> usize {
            text.slice(from, to).slice(0, 2).byte_at(index)
        }
        fn length(text: str, from: usize, to: usize) -> usize {
            text.slice(from, to).byte_len()
        }
        fn main() {
            print(consume("aéz", 1, 3, 1));
            length("aéz", 1, 3)
        }
        "#,
    )
    .unwrap();
    let optimized = vita::llvm::emit(&program);
    let baseline = vita::llvm::emit_with_lowering_options(
        &program,
        vita::llvm::LoweringOptions {
            native_proofs: false,
            ..Default::default()
        },
    );
    let functions = |llvm: &str, instruction: &str| {
        llvm.lines()
            .filter(|line| line.contains(instruction))
            .count()
    };
    let slice = "call i128 @__vita_text_slice_owned(";
    assert_eq!(
        functions(&baseline, slice) - functions(&optimized, slice),
        3
    );
    assert_eq!(
        functions(&optimized, "ptrtoint ptr") - functions(&baseline, "ptrtoint ptr"),
        0
    );
    assert_program(&program, "169\n2\n");
}

#[test]
fn bracket_string_slices_use_checked_byte_ranges() {
    redesign_support::assert_output(
        r#"
        fn source() -> str { print("source"); "Aก🙂B" }
        fn bound(n: usize) -> usize { print(n); n }
        $text = source()[bound(1)..bound(8)];
        print(text); print(text[0..3]); print(text[3..7].byte_len());
        print(text[text.byte_len()..text.byte_len()] == "");
        print(["May"][0][0..2]); print("Hi"[0..2] == "Hi".slice(0, 2));
        "#,
        "source\n1\n8\nก🙂\nก\n4\ntrue\nMa\ntrue\n",
    );
    for range in ["1..2", "2..0", "0..3"] {
        let program = vita::redesign::check(&format!(r#"print("é"[{range}]);"#)).unwrap();
        redesign_support::assert_native_failure(
            &program,
            vita::diagnostic::FailureKind::InvalidUtf8Slice,
        );
    }
}
