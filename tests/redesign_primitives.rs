mod redesign_support;

use redesign_support::{assert_error, assert_output};

#[test]
fn parses_all_numeric_widths_and_bool_without_losing_precision() {
    let mut source = String::new();
    for (ty, text, expected) in [
        ("i32", "-2147483648", "-2147483648i32"),
        ("i64", "9223372036854775807", "9223372036854775807i64"),
        (
            "i128",
            "-170141183460469231731687303715884105728",
            "-170141183460469231731687303715884105728i128",
        ),
        ("u32", "+4294967295", "4294967295u32"),
        ("u64", "18446744073709551615", "18446744073709551615u64"),
        ("usize", "3", "3usize"),
        ("f32", "-2.5E+1", "-25.0f32"),
        ("f64", ".125", "0.125f64"),
        (
            "f128",
            "18446744073709551617.",
            "18446744073709551617.0f128",
        ),
        ("bool", "true", "true"),
        ("bool", "false", "false"),
    ] {
        source.push_str(&format!(
            "{ty}::parse(\"{text}\") => {{ Result::Ok(v) => print(v == {expected}), Result::Err(e) => print(e), }};\n"
        ));
    }
    assert_output(&source, &"true\n".repeat(11));
}

#[test]
fn invalid_inputs_return_errors_that_can_be_matched() {
    let mut source = String::new();
    let invalid = [
        ("i32", ""),
        ("i32", "42x"),
        ("i32", "42 "),
        ("i64", "+"),
        ("i128", "170141183460469231731687303715884105728"),
        ("u32", "-0"),
        ("u64", "18446744073709551616"),
        ("usize", "-1"),
        ("f32", "1e999"),
        ("f64", "1e"),
        ("f128", "1.0\\0x"),
        ("bool", "True"),
    ];
    for (ty, text) in invalid {
        source.push_str(&format!(
            "{ty}::parse(\"{text}\") => {{ Result::Ok(v) => print(v), Result::Err(e) => print(e), }};\n"
        ));
    }
    assert_output(&source, &"invalid input\n".repeat(invalid.len()));
}

#[test]
fn numeric_methods_follow_integer_bounds_and_ieee_float_semantics() {
    assert_output(
        r#"
        fn clamp(n: i64) { n.min(8).max(-8) }
        $x: i32 = -4;
        print(x.abs()); print(x);
        print(clamp(100i64)); print(clamp(-100i64));
        $big: i128 = 18446744073709551617; print(big.max(1));
        $top: u64 = 18446744073709551615; print(top.min(1)); print(top.max(1));
        $negative: f32 = -9.0; print(negative.abs().sqrt() == 3.0);
        print(negative.sqrt().is_nan());
        $inf: f64 = 1.0 / 0.0; print(inf.is_finite());
        $sq: f128 = 36.0; print(sq.sqrt() == 6.0f128); print(sq.is_finite());
        "#,
        "4\n-4\n8\n-8\n18446744073709551617\n1\n18446744073709551615\ntrue\ntrue\nfalse\ntrue\ntrue\n",
    );
}

#[test]
fn formats_lexical_values_and_escaped_braces_into_an_owned_string() {
    assert_output(
        r#"
        fn label(who: str, score: i32) {
            $ok = true;
            $icon = '🌸';
            str::format("{{{who}}} {score}/{score} {ok}{icon}\0")
        }
        $s = label("Vita", 42);
        $alias = s;
        s = "new";
        print(alias);
        $wide: u64 = 18446744073709551615;
        $f: f32 = 1.5;
        $read = || str::format("{wide} {f}");
        print(read());
        print(str::format(""));
        print("{who}");
        "#,
        "{Vita} 42/42 true🌸\0\n18446744073709551615 1.50000000e+00\n\n{who}\n",
    );
}

#[test]
fn formats_positional_expressions_once_in_placeholder_order() {
    assert_output(
        r#"
        fn next(n: i32) { &n += 1; n }
        fn leave(n: i32) { str::format("{}{}{}", next(n), { return 7; }, next(n)) }
        $n = 0;
        print(str::format("Hello {}", 122 + 1));
        print(str::format("{n}/{}:{n}:{}:{n}", next(n), next(n)));
        print(str::format("{{{}}}{}", str::format("{}", 'ก'), "\0"));
        $render = || str::format("{}", n * 2);
        print(render()); print(leave(n)); print(n);
        "#,
        "Hello 123\n0/1:1:2:2\n{ก}\0\n4\n7\n3\n",
    );
}

#[test]
fn typed_format_preserves_extreme_values_and_owned_text() {
    let source = r#"
        fn render(s: str, narrow: i32, minimum: i64, maximum: u64, wide: i128, zero: usize) {
            str::format("{{{}}}{}:{narrow}:{minimum}:{maximum}:{wide}:{zero}:{s}", s, "")
        }
        fn replace(s: str) { &s = "new"; 0 }
        $original = str::format("old");
        $rendered = str::format("{original}{}", replace(original));
        print(original);
        print(rendered);
        print(str::format(""));
        print(str::format("{original}"));
        print(render("🌸\0", -2147483648, -9223372036854775808, 18446744073709551615,
            -170141183460469231731687303715884105727 - 1, 0));
        "#;
    let program = vita::redesign::check(source).unwrap();
    let ir = vita::llvm::emit(&program);
    assert!(ir.contains("call i64 @__vita_format_integer64"));
    assert!(ir.contains("call i64 @__vita_rt_primitives_render_integer"));
    assert!(
        ir.lines()
            .any(|line| line.contains("add i128") && line.ends_with(", 119"))
    );
    assert!(!ir.contains("call i128 @__vita_rt_primitives_format"));
    redesign_support::assert_program(
        &program,
        "new\nold0\n\nnew\n{🌸\0}:-2147483648:-9223372036854775808:18446744073709551615:-170141183460469231731687303715884105728:0:🌸\0\n",
    );
}

#[test]
fn text_methods_use_unicode_scalars_and_preserve_embedded_nul() {
    assert_output(
        r#"
        $s = "　ก🌸\0x ";
        $clean = s.trim();
        print(clean);
        print(clean.byte_len()); print(clean.char_count());
        print(clean.contains("🌸\0")); print(clean.contains("")); print(clean.contains("xx"));
        print("".trim().char_count()); print("　 ".trim().byte_len());
        print(' '.is_whitespace()); print('ก'.is_whitespace());
        print('0'.is_ascii_digit()); print('๙'.is_ascii_digit());
        "#,
        "ก🌸\0x\n9\n4\ntrue\ntrue\nfalse\n0\n0\ntrue\nfalse\ntrue\nfalse\n",
    );
}

#[test]
fn evaluates_receiver_before_arguments_and_respects_early_return() {
    assert_output(
        r#"
        fn replace(source: str) { &source = "changed"; "old" }
        fn early(source: str) {
            source.contains({ return 7; });
        }
        $s = str::format("old");
        print(s.contains(replace(s)));
        print(s);
        print(early(s));
        "#,
        "true\nchanged\n7\n",
    );
}

#[test]
fn rejects_unknown_placeholders_bad_templates_and_inapplicable_methods() {
    for source in [
        r#"str::format("{typo}")"#,
        r#"str::format("{")"#,
        r#"str::format("}")"#,
        r#"str::format("{}")"#,
        r#"str::format("{a + 1}")"#,
        r#"$text = "hello"; str::format(text)"#,
        r#"$xs = [1]; str::format("{xs}")"#,
        r#"str::format("{}", 1, 2)"#,
        r#"str::format("{{}}", 1)"#,
        r#"str::format("{x}", 1)"#,
        r#"str::format("{}", [1, 2])"#,
        r#"i32::parse(42)"#,
        r#"char::parse("x")"#,
        r#"$a = true; a.abs()"#,
        r#"$a = 1u32; a.abs()"#,
        r#"$a = 1; a.sqrt()"#,
        r#"$a = 1; a.min(2u32)"#,
        r#"$a = "abc"; a.contains('b')"#,
        r#"$a = "abc"; a.trim(0)"#,
    ] {
        assert_error(source);
    }
}

#[test]
fn string_lower_and_upper_use_full_unicode_casing() {
    assert_output(
        r#"
        $s = str::format("Vita Straße İı ก🌙\0");
        print(s.lower()); print(s.upper()); print(s);
        print("ΟΣ ΟΣΑ Σ ΟΣ́ ΟΣ́Α".lower());
        print("ﬃ𐐨".upper()); print("𐐀".lower());
        print("".lower().upper());
        print(str::format("unchanged").lower().upper());
        "#,
        "vita straße i\u{307}ı ก🌙\0\nVITA STRASSE İI ก🌙\0\nVita Straße İı ก🌙\0\nος οσα σ ος́ οσ́α\nFFI𐐀\n𐐨\n\nUNCHANGED\n",
    );
}
