mod redesign_support;

use redesign_support::{assert_error, assert_output};

#[test]
fn scientific_functions_agree_across_execution_modes() {
    assert_output(
        r#"
        fn tests(x: f64) {
            print((x.exp().ln() - x).abs() < 0.000000000001f64);
            print(8.0f64.log2() == 3.0f64);
            print(100.0f64.log10() == 2.0f64);
            print(0.0f64.sin() == 0.0f64);
            print(0.0f64.cos() == 1.0f64);
            print((x.tan().atan() - x).abs() < 0.000000000001f64);
            print((x.sin().asin() - x).abs() < 0.000000000001f64);
            print((x.cos().acos() - x).abs() < 0.000000000001f64);
            print(x.sinh() > x);
            print(x.cosh() > 1.0f64);
            print(x.tanh() < x);
            print((-1.25f64).floor() == -2.0f64);
            print((-1.25f64).ceil() == -1.0f64);
            print((-1.5f64).round() == -2.0f64);
            print((-1.5f64).trunc() == -1.0f64);
            print(2.0f64.pow(8.0f64) == 256.0f64);
            print(3.0f64.hypot(4.0f64) == 5.0f64);
            print(1.0f64.atan2(0.0f64) > 1.5f64);
            print((-1.0f64).ln().is_nan());
            print(!0.0f64.ln().is_finite());
        }
        tests(0.5f64);
        $x: f32 = 0.25;
        print((x.exp().ln() - x).abs() < 0.000001f32);
        print(2.0f32.pow(3.0f32) == 8.0f32);
        "#,
        &"true\n".repeat(22),
    );
}

#[test]
fn scientific_functions_reject_unsupported_types_and_arity() {
    assert_error("print(1.0f128.exp());");
    assert_error("print(1i32.sin());");
    assert_error("print(2.0f32.pow(2.0f64));");
    assert_error("print(2.0f32.pow());");
}
