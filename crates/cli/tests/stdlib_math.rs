use std::fs;
use std::process::{Command, Output};

#[path = "../../../tests/redesign_support/mod.rs"]
mod support;
use support::Scratch;

fn output(command: &mut Command) -> Output {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result
}

#[test]
fn math_planet_exports_scientific_functions() {
    let scratch = Scratch::new();
    let source = scratch.0.join("math.vita");
    fs::write(
        &source,
        r#"
        #stdlib::math;
        print(math::gcd(48, 18) == 6);
        print(math::gcd(0, 0) == 0);
        print(math::sqrt(81.0) == 9.0f64);
        print(math::abs(-1.0) == 1.0f64);
        print((math::sin(math::pi() / 2.0) - 1.0).abs() < 0.000000001f64);
        print((math::ln(math::e()) - 1.0).abs() < 0.000000001f64);
        print(math::pow(2.0, 10.0) == 1024.0f64);
        print(math::hypot(3.0, 4.0) == 5.0f64);
        "#,
    )
    .unwrap();

    let vitac = env!("CARGO_BIN_EXE_vitac");
    let expected = "true\n".repeat(8);
    assert_eq!(
        output(Command::new(vitac).arg("run").arg(&source)).stdout,
        expected.as_bytes()
    );
    for level in ["-O0", "-O2"] {
        let native = scratch.0.join(format!("math{level}"));
        output(
            Command::new(vitac)
                .arg(level)
                .arg(&source)
                .arg("-o")
                .arg(&native),
        );
        assert_eq!(
            output(&mut Command::new(native)).stdout,
            expected.as_bytes()
        );
    }
}
