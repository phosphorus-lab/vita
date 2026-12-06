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
fn string_subscripts_count_unicode_scalars() {
    let program = vita::redesign::check(
        r#"
        fn source() -> str { print("source"); "Aก🙂B" }
        fn bound(n: usize) -> usize { print(n); n }
        $text = source()[bound(1)..bound(3)];
        print(text); print(text[0..1]); print(text[1..2].byte_len());
        print(text[text.char_count()..text.char_count()] == "");
        print(["May"][0][0..2]); print("ก🙂".slice(0, 3));
        print(source()[bound(2)]); print("AกB"[2]);
        $words = ["ก "]; print(words[0][1].is_whitespace());
        $decomposed = "é"; print(decomposed[1] == '́');
        print("ก🙂B"[1..3][0..1][0]); print("".char_count());
        print("a\0b"[1] == '\0'); print("AกB"[1..2].byte_at(0));
        "#,
    )
    .unwrap();
    let expected =
        "source\n1\n3\nก🙂\nก\n4\ntrue\nMa\nก\nsource\n2\n🙂\nB\ntrue\ntrue\n🙂\n0\ntrue\n224\n";
    assert_program(&program, expected);
    let baseline = vita::llvm::emit_with_lowering_options(
        &program,
        vita::llvm::LoweringOptions {
            native_proofs: false,
            ..Default::default()
        },
    );
    redesign_support::assert_program_with_ir(&program, expected, 1_000_000, baseline);
}

#[test]
fn string_subscripts_reject_invalid_scalar_indices() {
    for subscript in ["1", "2..2", "1..0", "0..2", "18446744073709551615usize"] {
        let program = vita::redesign::check(&format!(r#"print("é"[{subscript}]);"#)).unwrap();
        redesign_support::assert_native_failure(&program, vita::diagnostic::FailureKind::Bounds);
    }
    redesign_support::assert_error(r#"$s = "abc"; s[1] = 'x';"#);
}

#[test]
fn string_iteration_decodes_once_per_scalar_and_preserves_control_flow() {
    let program = vita::redesign::check(
        r#"
        fn source() -> str { print("once"); "Aก🙂é\0!" }
        fn first(s: str) { * ch: s { return ch; } '?' }
        fn find(s: str, n: i32) {
            ? n > 0 { return find(s, n - 1); }
            * ch: s { return ch; }
            '?'
        }
        * ch: source() {
            ? ch == 'ก' { continue; }
            ? ch == '!' { break; }
            print(ch);
        }
        $s = str::format("éก🙂"); $alias = s;
        * ch: s {
            &alias = "changed";
            print(ch); &ch = 'x';
        }
        print(s); print(first("")); print(first("🙂")); print(find("ก", 2));
        * ch: "" { print("unexpected"); }
        * ch: "Aก🙂B"[1..3] { * part: "ok" { print(part); } print(ch); }
        "#,
    )
    .unwrap();
    let expected = "once\nA\n🙂\ne\ń\n\0\né\nก\n🙂\nchanged\n?\n🙂\nก\no\nk\nก\no\nk\n🙂\n";
    assert_program(&program, expected);
    let baseline = vita::llvm::emit_with_lowering_options(
        &program,
        vita::llvm::LoweringOptions {
            native_proofs: false,
            ..Default::default()
        },
    );
    redesign_support::assert_program_with_ir(&program, expected, 1_000_000, baseline);
}

#[test]
fn inclusive_slices_include_the_last_scalar_or_array_element() {
    let program = vita::redesign::check(
        r#"
        fn bound(label: str, i: usize) { print(label); i }
        $s = "Aก🙂B";
        * ch: s[bound("from", 1)..=bound("to", 2)] { print(ch); }
        print(s[3..=3]); print(s[1..=2][1..=1].byte_len());
        $values = [10, 20, 30];
        $view = values[bound("m", 1)..=bound("n", 2)];
        &view[1] = 99; print(values[2]); print(view.len());
        print(values[2..=2][0]);
        $matrix = [[1, 2], [3, 4]];
        print(matrix[1..=1][0][0..=1][1]);
        "#,
    )
    .unwrap();
    let expected = "from\nto\nก\n🙂\nB\n4\nm\nn\n99\n2\n99\n4\n";
    assert_program(&program, expected);
    let baseline = vita::llvm::emit_with_lowering_options(
        &program,
        vita::llvm::LoweringOptions {
            native_proofs: false,
            ..Default::default()
        },
    );
    redesign_support::assert_program_with_ir(&program, expected, 1_000_000, baseline);
}

#[test]
fn inclusive_slices_report_invalid_endpoints_as_bounds_errors() {
    for expr in [
        r#""ก🙂"[1..=0]"#,
        r#""ก🙂"[0..=2].byte_len()"#,
        r#"""[0..=0]"#,
        r#""a"[0..=18446744073709551615usize]"#,
        "[10, 20][1..=0]",
        "[10, 20][0..=2]",
        "[10][0..=18446744073709551615usize]",
    ] {
        let program = vita::redesign::check(&format!("$slice = {expr};")).unwrap();
        redesign_support::assert_native_failure(&program, vita::diagnostic::FailureKind::Bounds);
    }
}
