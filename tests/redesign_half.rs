mod redesign_support;

use redesign_support::{assert_error, assert_output};

#[test]
fn half_values_round_and_execute_as_distinct_numeric_types() {
    assert_output(
        r#"
        fn double_half(x: f16) -> f16 { x + x }
        fn double_bfloat(x: bf16) -> bf16 { x + x }
        fn verify(h: f16, b: bf16) {
            print(f64::from(double_half(h)) == 3.0f64);
            print(f64::from(double_bfloat(b)) == 3.0f64);
            print(h > f16::from(1.0f64));
            print(b > bf16::from(1.0f64));
            print(f64::from(h * h) == 2.25f64);
            print(f64::from(b * b) == 2.25f64);
            print(f64::from(h / h) == 1.0f64);
            print(f64::from(b / b) == 1.0f64);
            print((-h).abs() == h);
            print((-b).abs() == b);
            print(h.is_finite());
            print(b.is_finite());
            print(h);
            print(b);
            $z = f16::from(0.0f64);
            $w = bf16::from(0.0f64);
            print((z/z).is_nan());
            print((w/w).is_nan());
            print(!(h/z).is_finite());
            print(!(b/w).is_finite());
            print(z == -z);
            print(w == -w);
            print(f64::from(bf16::from(h)) == 1.5f64);
            print(f64::from(f16::from(b)) == 1.5f64);
            $arr = [h, f16::from(3.0f64)];
            arr[0] += arr[1];
            print(f64::from(arr[0]) == 4.5f64);
            $arrb = [b, bf16::from(3.0f64)];
            arrb[0] += arrb[1];
            print(f64::from(arrb[0]) == 4.5f64);
            print(str::format("{}",h));
            print(str::format("{}",b));
        }
        verify(f16::from(1.5f64), bf16::from(1.5f64));
        print(f64::from(f16::from(1.00048828125f64)) == 1.0f64);
        print(f64::from(f16::from(1.000488281250001f64)) == 1.0009765625f64);
        print(f64::from(bf16::from(1.00390625f64)) == 1.0f64);
        print(f64::from(bf16::from(1.003906250000001f64)) == 1.0078125f64);
        print(f64::from(f16::from(65504.0f64)) == 65504.0f64);
        print(!f16::from(65520.0f64).is_finite());
        print(f64::from(f16::from(2.98023223876953125e-8f64)) == 0.0f64);
        print(f64::from(f16::from(5.9604644775390625e-8f64)) == 5.9604644775390625e-8f64);
        "#,
        &format!(
            "{}1.50000000e+00\n1.50000000e+00\n{}1.50000000e+00\n1.50000000e+00\n{}",
            "true\n".repeat(12),
            "true\n".repeat(10),
            "true\n".repeat(8)
        ),
    );
}

#[test]
fn unsupported_operations_require_explicit_conversion() {
    for source in [
        "print(65520.0f16);",
        "print(1e99bf16);",
        "print(f16::from(true));",
        "print(f16::from(1.0f128));",
        "print(f16::from(1.0).pow(2.0bf16));",
    ] {
        assert_error(source);
    }
}

#[test]
fn half_literals_round_directly_from_decimal() {
    assert_output(
        r#"
        $a: f16 = 1.5;
        $b: bf16 = 1.5;
        print(a == 1.5f16);
        print(b == 1.5bf16);
        print(f64::from(1.00048828125f16) == 1.0f64);
        print(f64::from(1.00048828125000000000000001f16) == 1.0009765625f64);
        print(f64::from(1.00048828124999999999999999f16) == 1.0f64);
        print(f64::from(1.00390625bf16) == 1.0f64);
        print(f64::from(1.00390625000000000000000001bf16) == 1.0078125f64);
        print(f64::from(1.00390624999999999999999999bf16) == 1.0f64);
        print(f64::from(2.98023223876953125e-8f16) == 0.0f64);
        print(f64::from(2.9802322387695312500001e-8f16) == 5.9604644775390625e-8f64);
        print(f64::from(65519.9999999999999f16) == 65504.0f64);
    "#,
        &"true\n".repeat(11),
    );
}

#[test]
fn half_parse_matches_direct_literal_rounding_and_reports_invalid_input() {
    assert_output(
        r#"
        f16::parse("1.00048828125000000000000001") => { Result::Ok(v) => print(v == 1.0009765625f16), Result::Err(e) => print(e), };
        f16::parse("-1.00048828125000000000000001") => { Result::Ok(v) => print(v == -1.0009765625f16), Result::Err(e) => print(e), };
        f16::parse("1.00048828124999999999999999") => { Result::Ok(v) => print(v == 1.0f16), Result::Err(e) => print(e), };
        bf16::parse("1.00390625") => { Result::Ok(v) => print(v == 1.0bf16), Result::Err(e) => print(e), };
        bf16::parse("1.00390625000000000000000001") => { Result::Ok(v) => print(v == 1.0078125bf16), Result::Err(e) => print(e), };
        f16::parse("2.9802322387695312500001e-8") => { Result::Ok(v) => print(v == 5.9604644775390625e-8f16), Result::Err(e) => print(e), };
        f16::parse("65519.9999999999999") => { Result::Ok(v) => print(v == 65504.0f16), Result::Err(e) => print(e), };
        f16::parse("65520") => { Result::Ok(v) => print(v), Result::Err(e) => print(e), };
        bf16::parse("1e999") => { Result::Ok(v) => print(v), Result::Err(e) => print(e), };
        f16::parse("1.0x") => { Result::Ok(v) => print(v), Result::Err(e) => print(e), };
    "#,
        &format!("{}{}", "true\n".repeat(7), "invalid input\n".repeat(3)),
    );
}

#[test]
fn portable_narrow_conversions_have_no_backend_half_instructions() {
    let source = r#"
        fn h(x: f64) -> f16 { f16::from(x) }
        fn b(x: f64) -> bf16 { bf16::from(x) }
        print(h(1.0004882812500002f64) == 1.0009765625f16);
        print(b(1.0039062500000002f64) == 1.0078125bf16);
        print(h(1.00048828125f64) == 1.0f16);
        print(b(1.00390625f64) == 1.0bf16);
        print(b(-1.0039062500000002f64) == -1.0078125bf16);
        print(b(-1.00390625f64) == -1.0bf16);
        print(bf16::from(1.00390625f32) == 1.0bf16);
        print(bf16::from(1.0039064f32) == 1.0078125bf16);
        print(bf16::from(-1.0039064f32) == -1.0078125bf16);
        print(bf16::from(0.0f32 / 0.0f32).is_nan());
        print(b(4.591774807899561e-41f64) == 0.0bf16);
        print(b(4.591774807899562e-41f64) == 9.183549615799121e-41bf16);
        print(1.0f64 / f64::from(b(-4.591774807899561e-41f64)) < 0.0f64);
        print(f64::from(h(5.9604644775390625e-8f64)) == 5.9604644775390625e-8f64);
        print(f64::from(b(9.183549615799121e-41f64)) == 9.183549615799121e-41f64);
        print(!h(65520.0f64).is_finite());
        print(!b(3.4028236692093846e38f64).is_finite());
        print(h(0.0f64 / 0.0f64).is_nan());
        print(b(0.0f64 / 0.0f64).is_nan());
        print(1.0f64 / f64::from(h(-0.0f64)) < 0.0f64);
        print(1.0f64 / f64::from(b(-0.0f64)) < 0.0f64);
        f16::parse("1.00048828125000000000001") => { Ok(v) => print(v == 1.0009765625f16), Err(e) => print(e), };
        bf16::parse("1.00390625000000000000001") => { Ok(v) => print(v == 1.0078125bf16), Err(e) => print(e), };
    "#;
    let program = vita::redesign::check(source).unwrap();
    let ir = vita::llvm::emit(&program);
    for unsupported in [
        " to bfloat",
        " to half",
        "bitcast bfloat ",
        "bitcast half ",
        "fpext bfloat ",
        "fpext half ",
        "fcmp oeq bfloat ",
        "fcmp oeq half ",
    ] {
        assert!(!ir.contains(unsupported), "{unsupported}");
    }
    redesign_support::assert_program_with_ir(&program, &"true\n".repeat(23), 1_000_000, ir);
}
