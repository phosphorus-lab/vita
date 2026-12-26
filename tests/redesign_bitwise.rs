mod redesign_support;
use redesign_support::{assert_error, assert_native_failure, assert_output};
use vita::diagnostic::FailureKind;

#[test]
fn bitwise_integer_results_preserve_width_and_precedence() {
    assert_output(
        "
        $wide: i128 = 18446744073709551616 | 1;
        print(wide);
        print(wide & -1);
        print(9223372036854775808u64 | 1);
        print(18446744073709551615u64 & 3);
        print(-8i32 | 3);
        print(-1i64 & 3);
        print(1 | 2u32);
        print(12usize & 10);
        print(1 | 2 & 4);
        print(4 & 1 + 3 == 4 && true || false);
        print(1 | 2 < 4);
        ",
        "18446744073709551617\n18446744073709551617\n9223372036854775809\n3\n-5\n3\n3\n8\n1\ntrue\ntrue\n",
    );
}

#[test]
fn bitwise_is_eager_and_coexists_with_short_circuit_and_prefix_operators() {
    assert_output(
        "
        $calls = 0;
        $count = |n: i32| { &calls = calls * 10 + (n + 2); n };
        $read = || calls;
        print(count(0) & count(5));
        print(count(-1) | count(5));
        print(false && count(0) == 0);
        print(true || count(0) == 0);
        print(read());
        ",
        "0\n-1\nfalse\ntrue\n2717\n",
    );
}

#[test]
fn bitwise_requires_matching_integer_types() {
    for source in [
        "true | false",
        "true & false",
        "1.0 & 2.0",
        "'a' | 'b'",
        r#""a" & "b""#,
    ] {
        let error = vita::redesign::check(source).unwrap_err();
        assert_eq!(error.message, "bitwise operators require integer operands");
    }
    assert_error("1i32 | 2i64");
}

#[test]
fn shifts_and_xor_preserve_fixed_width_integer_bits() {
    assert_output(
        r#"
        fn shift(n: u64, count: u64) -> u64 { n << count }
        print(shift(7u64, 3u64));
        print(56u64 >> 3);
        print(-8i64 >> 2);
        print(1u32 << 31);
        print((1u32 << 31) << 1);
        print(1i32 << 31);
        print(1i128 << 127);
        print(-1i128 >> 127);
        print(1 | 2 ^ 3 & 4);
        print(1 << 1 + 2);
        print(7 << 3 == 56);
        print(7 ^ 3);
        print(-1i64 ^ 3i64);
        $row = [1; 1 << 2]; print(row.len());
        "#,
        "56\n7\n-2\n2147483648\n0\n-2147483648\n-170141183460469231731687303715884105728\n-1\n3\n8\ntrue\n4\n-4\n4\n",
    );
}

#[test]
fn shifts_check_the_count_and_preserve_evaluation_order() {
    for source in [
        "fn shift(x: u64, n: u64) -> u64 { x << n } print(17); print(shift(1u64, 64u64));",
        "fn shift(x: i32, n: i32) -> i32 { x >> n } print(17); print(shift(1, -1));",
        "print(1i128 << 128);",
        "print(17); $unused = 1 << 32;",
    ] {
        let program = vita::redesign::check(source).unwrap();
        assert_native_failure(&program, FailureKind::ShiftCount);
    }
    for source in [
        "print(1.0f32 ^ 2.0f32);",
        "print(true << false);",
        "print(1 < < 2);",
    ] {
        assert_error(source);
    }
}

#[test]
fn float_bitcasts_round_trip_exact_ieee_representations() {
    assert_output(
        r#"
        fn single(n: u32) -> u32 { f32::from_bits(n).to_bits() }
        fn double(n: u64) -> u64 { f64::from_bits(n).to_bits() }
        print(single(2147483648u32));
        print(single(2141266757u32));
        print(single(4294967295u32));
        print(single(1u32));
        print(double(9223372036854775808u64));
        print(double(9221120237041090561u64));
        print(double(18446744073709551615u64));
        print(double(1u64));
        print(f32::from_bits(1065353216u32) == 1.0f32);
        print(f64::from_bits(4607182418800017408u64) == 1.0f64);
        $bits: u32 = f32::to_bits(1.0f32);
        print(bits);
        "#,
        "2147483648\n2141266757\n4294967295\n1\n9223372036854775808\n9221120237041090561\n18446744073709551615\n1\ntrue\ntrue\n1065353216\n",
    );
    for source in [
        "print(f32::from_bits(1u64));",
        "print(f64::from_bits(-1i64));",
    ] {
        assert_error(source);
    }
}
