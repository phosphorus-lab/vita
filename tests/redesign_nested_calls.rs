mod redesign_support;

use redesign_support::assert_output;

#[test]
fn a_callable_in_the_capture_environment_can_be_invoked() {
    assert_output(
        "$double = |$i32 n| n * 2; $twice = |$i32 n| double(double(n)); twice(3)",
        "12\n",
    );
}

#[test]
fn nested_callable_writeback_detaches_only_the_projected_environment() {
    assert_output(
        r#"
        $seed = 0;
        $next = || { seed += 1; seed };
        $outer = || next();
        print(outer());
        print(outer());
        $values = [next];
        print(values[0]());
        print(values[0]());
        next()
        "#,
        "1\n2\n1\n2\n1\n",
    );
}
