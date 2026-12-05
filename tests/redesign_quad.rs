#![cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
mod redesign_support;
use redesign_support::{assert_error, assert_output};

#[test]
fn quad_retains_binary128_precision_through_shared_update() {
    assert_output(
        "$x: f128 = 1.0; $y = x; &y += 1.92592994438723585305597794258492732e-34f128; print(x > 1.0f128); print(x - 1.0f128 == 1.92592994438723585305597794258492732e-34f128); x = 1.0f128; x",
        "true\ntrue\n1.00000000000000000000000000000000000e+00\n",
    );
}
#[test]
fn quad_infinity_and_unordered_comparisons_agree() {
    assert_output(
        "$z: f128 = 0.0; $n = z / z; print(n); print(n != n); print(n <= z); 1.0f128 / z",
        "nan\ntrue\nfalse\ninf\n",
    );
    assert_error("$x: f128 = 1.0e99999f128; x");
}

#[test]
fn quad_comparison_orders_negative_values_and_equates_signed_zero() {
    assert_output(
        "print(-2.0f128 < -1.0f128); print(-1.0f128 < 0.0f128); print(-0.0f128 == 0.0f128); print(-0.0f128 < 1.0f128); print(-0.0f128 < 0.0f128);",
        "true\ntrue\ntrue\ntrue\nfalse\n",
    );
}
