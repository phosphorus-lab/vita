mod redesign_support;

use redesign_support::{assert_error, assert_output};

#[test]
fn checked_arithmetic_returns_values_and_errors_for_every_integer_type() {
    let mut source = String::new();
    let mut expected = String::new();
    for (ty, max, min) in [
        ("i32", i32::MAX.to_string(), i32::MIN.to_string()),
        ("i64", i64::MAX.to_string(), i64::MIN.to_string()),
        ("i128", i128::MAX.to_string(), i128::MIN.to_string()),
        ("u32", u32::MAX.to_string(), "0".into()),
        ("u64", u64::MAX.to_string(), "0".into()),
        ("usize", u64::MAX.to_string(), "0".into()),
    ] {
        for op in ["add", "sub", "mul", "div", "rem"] {
            source.push_str(&format!(
                "fn {ty}_{op}(a: {ty}, b: {ty}) {{ {ty}::checked_{op}(a, b) }}\n"
            ));
        }
        source.push_str(&format!(
            "fn {ty}_neg(a: {ty}) {{ {ty}::checked_neg(a) }}\n"
        ));
        let mut check = |op: &str, operands: &str, result: &str| {
            source.push_str(&format!(
                "{ty}_{op}({operands}) => {{ Result::Ok(v) => print(v), Result::Err(e) => print(e), }};\n"
            ));
            expected.push_str(result);
            expected.push('\n');
        };
        for (op, operands, result) in [
            ("add", "3, 4", "7"),
            ("sub", "4, 3", "1"),
            ("mul", "3, 4", "12"),
            ("div", "12, 5", "2"),
            ("rem", "12, 5", "2"),
            ("neg", "0", "0"),
            ("add", &format!("{max}, 1"), "integer overflow"),
            ("sub", &format!("{min}, 1"), "integer overflow"),
            ("mul", &format!("{max}, 2"), "integer overflow"),
            ("div", &format!("{min}, 0"), "division by zero"),
            ("rem", &format!("{min}, 0"), "division by zero"),
        ] {
            check(op, operands, result);
        }
        if ty.starts_with('i') {
            check("neg", "3", "-3");
            check("neg", &min, "integer overflow");
            check("div", &format!("{min}, -1"), "integer overflow");
            check("rem", &format!("{min}, -1"), "integer overflow");
            check("div", "-12, 5", "-2");
            check("rem", "-12, 5", "-2");
        } else {
            check("neg", "1", "integer overflow");
        }
    }
    assert_output(&source, &expected);
}

#[test]
fn checked_operands_are_typed_and_evaluated_in_source_order() {
    assert_error("i64::checked_add(1)");
    assert_error("i64::checked_neg(1, 2)");
    assert_error("i64::checked_add(1i32, 2i64)");
    assert_error("f64::checked_add(1.0, 2.0)");

    assert_output(
        r#"
        fn operand(n: i64) { print(n); n }
        fn stop() {
            i64::checked_add(operand(3), { return 4; });
        }
        i64::checked_sub(operand(9), operand(4)) => {
            Result::Ok(n) => print(n),
            Result::Err(e) => print(e),
        };
        print(stop());
        "#,
        "9\n4\n5\n3\n4\n",
    );
}
