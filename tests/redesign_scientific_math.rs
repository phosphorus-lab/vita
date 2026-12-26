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

#[test]
fn narrow_methods_round_host_binary64_results_to_the_declared_type() {
    let mut source = String::new();
    for ty in ["f16", "bf16"] {
        source.push_str(&format!(
            r#"
            fn check_{ty}(x: {ty}) {{
                print(9.0{ty}.sqrt() == 3.0{ty});
                print(x.sqrt() == {ty}::from(f64::from(x).sqrt()));
                print((-1.0{ty}).sqrt().is_nan());
                print(!(-0.0{ty}).sqrt().is_nan());
                print(1.0{ty} / (-0.0{ty}).sqrt() < 0.0{ty});
                print((1.0{ty} / 0.0{ty}).sqrt() == 1.0{ty} / 0.0{ty});
                print(x.exp() == {ty}::from(f64::from(x).exp()));
                print(x.ln() == {ty}::from(f64::from(x).ln()));
                print(8.0{ty}.log2() == 3.0{ty});
                print(100.0{ty}.log10() == 2.0{ty});
                print(x.sin() == {ty}::from(f64::from(x).sin()));
                print(x.cos() == {ty}::from(f64::from(x).cos()));
                print(x.tan() == {ty}::from(f64::from(x).tan()));
                print(x.asin() == {ty}::from(f64::from(x).asin()));
                print(x.acos() == {ty}::from(f64::from(x).acos()));
                print(x.atan() == {ty}::from(f64::from(x).atan()));
                print(x.sinh() == {ty}::from(f64::from(x).sinh()));
                print(x.cosh() == {ty}::from(f64::from(x).cosh()));
                print(x.tanh() == {ty}::from(f64::from(x).tanh()));
                print((-1.25{ty}).floor() == -2.0{ty});
                print((-1.25{ty}).ceil() == -1.0{ty});
                print((-1.5{ty}).round() == -2.0{ty});
                print((-1.5{ty}).trunc() == -1.0{ty});
                print(2.0{ty}.pow(8.0{ty}) == 256.0{ty});
                print(x.atan2(0.5{ty}) == {ty}::from(f64::from(x).atan2(0.5f64)));
                print(3.0{ty}.hypot(4.0{ty}) == 5.0{ty});
                print((-1.0{ty}).ln().is_nan());
                print(!0.0{ty}.ln().is_finite());
                print(!(1000.0{ty}).exp().is_finite());
            }}
            check_{ty}(0.5{ty});
        "#
        ));
    }
    source.push_str(
        "print(5.9604644775390625e-8f16.sqrt() == 0.000244140625f16);
print(9.183549615799121e-41bf16.sqrt() == bf16::from(9.183549615799121e-41f64.sqrt()));
",
    );
    assert_output(&source, &"true\n".repeat(60));
}
