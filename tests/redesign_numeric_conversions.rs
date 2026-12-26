mod redesign_support;

use redesign_support::{assert_error, assert_native_failure, assert_output};
use vita::diagnostic::FailureKind;

#[test]
fn conversions_preserve_ties_even_without_double_rounding() {
    let midpoint_bf16 = (1i128 << 60) + (1i128 << 52);
    let midpoint_f32 = (1i128 << 60) + (1i128 << 36);
    let midpoint_f64 = (1i128 << 100) + (1i128 << 47);
    let source = format!(
        r#"
        fn brain(x: i128) -> bf16 {{ bf16::from(x) }}
        fn single(x: i128) -> f32 {{ f32::from(x) }}
        fn double(x: i128) -> f64 {{ f64::from(x) }}
        print(brain({midpoint_bf16}i128) == {lo_bf16}.0bf16);
        print(brain({high_bf16}i128) == {hi_bf16}.0bf16);
        print(brain(-{high_bf16}i128) == -{hi_bf16}.0bf16);
        print(single({midpoint_f32}i128) == {lo_bf16}.0f32);
        print(single({high_f32}i128) == {hi_f32}.0f32);
        print(double({midpoint_f64}i128) == {lo_f64}.0f64);
        print(double({high_f64}i128) == {hi_f64}.0f64);
        print(f16::from(2049) == 2048.0f16);
        print(f16::from(2051) == 2052.0f16);
        print(f16::from(-2051) == -2052.0f16);
        print(f16::from(65519) == 65504.0f16);
        print(!f16::from(65520).is_finite());
        print(bf16::from(257) == 256.0bf16);
        print(bf16::from(259) == 260.0bf16);
        print(f64::from(9223372036854775808u64) == 9223372036854775808.0f64);
        print(bf16::from(18446744073709551615u64) == 18446744073709551616.0bf16);
        print(bf16::from(-170141183460469231731687303715884105728i128) == -170141183460469231731687303715884105728.0bf16);
        print(bf16::from(0usize) == 0.0bf16);
        "#,
        high_bf16 = midpoint_bf16 + 1,
        lo_bf16 = 1i128 << 60,
        hi_bf16 = (1i128 << 60) + (1i128 << 53),
        high_f32 = midpoint_f32 + 1,
        hi_f32 = (1i128 << 60) + (1i128 << 37),
        high_f64 = midpoint_f64 + 1,
        lo_f64 = 1i128 << 100,
        hi_f64 = (1i128 << 100) + (1i128 << 48),
    );
    assert_output(&source, &"true\n".repeat(18));
}

#[test]
fn float_to_integer_truncates_and_checks_the_truncated_value() {
    assert_output(
        r#"
        fn convert(x: f64) -> i32 { i32::from(x) }
        fn unsigned(x: f64) -> u64 { u64::from(x) }
        print(convert(12.75f64) == 12);
        print(convert(-12.75f64) == -12);
        print(convert(2147483647.5f64) == 2147483647);
        print(convert(-2147483648.5f64) == -2147483648);
        print(unsigned(-0.75f64) == 0u64);
        print(unsigned(9223372036854775808.0f64) == 9223372036854775808u64);
        print(i128::from(-170141183460469231731687303715884105728.0f64) == -170141183460469231731687303715884105728i128);
        print(i64::from(-5.75f16) == -5i64);
        print(u32::from(5.75bf16) == 5u32);
        print(usize::from(3.9f32) == 3usize);
        print(i64::from(-0.0f16) == 0i64);
        "#,
        &"true\n".repeat(11),
    );
}

#[test]
fn float_to_integer_never_admits_nonfinite_or_out_of_range_values() {
    for source in [
        "fn cast(x: f64) -> i32 { i32::from(x) } print(cast(2147483648.0f64));",
        "fn cast(x: f64) -> i32 { i32::from(x) } print(cast(-2147483649.0f64));",
        "fn cast(x: f64) -> u64 { u64::from(x) } print(cast(18446744073709551616.0f64));",
        "fn cast(x: f64) -> u64 { u64::from(x) } print(cast(-1.0f64));",
        "fn cast(x: f32) -> i32 { i32::from(x) } print(cast(0.0f32 / 0.0f32));",
        "fn cast(x: bf16) -> i64 { i64::from(x) } print(cast(1.0bf16 / 0.0bf16));",
        "fn cast(x: f16) -> i64 { i64::from(x) } print(cast(-1.0f16 / 0.0f16));",
        "fn cast(x: f64) -> i128 { i128::from(x) } print(cast(170141183460469231731687303715884105728.0f64));",
    ] {
        let program = vita::redesign::check(source).unwrap();
        assert_native_failure(&program, FailureKind::Overflow);
    }
}

#[test]
fn conversions_reject_non_numeric_and_unsupported_quad_arguments() {
    for source in [
        "print(f16::from(true));",
        "print(i32::from(true));",
        "print(i32::from(1.0f128));",
        "print(f128::from(1));",
    ] {
        assert_error(source);
    }
}
