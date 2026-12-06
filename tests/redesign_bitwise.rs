mod redesign_support;

use redesign_support::{assert_error, assert_output};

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
