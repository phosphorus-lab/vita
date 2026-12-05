mod redesign_support;

use redesign_support::assert_output;

#[test]
fn i128_literals_cells_and_native_output_preserve_full_width() {
    assert_output(
        "
        fn read(source: i128) { source }
        $min: i128 = -170141183460469231731687303715884105728;
        $max: i128 = 170141183460469231731687303715884105727;
        $big: i128 = 18446744073709551616;
        $alias = big;
        &alias += 2;
        print(read(big));
        print(min);
        print(max - 1);
        ",
        "18446744073709551618\n-170141183460469231731687303715884105728\n170141183460469231731687303715884105726\n",
    );
}

#[test]
fn text_and_character_values_use_utf8_and_shared_cells() {
    assert_output(
        r#"
        fn label(x: str) { x }
        $s = label("สวัสดี\0🌸");
        $alias = s;
        &alias = "ok\0é";
        print(s);
        print('🌸');
        print('é' > 'Z');
        print(s == "ok\0é");
        "#,
        "ok\0é\n🌸\ntrue\ntrue\n",
    );
}

#[test]
fn floating_point_defaults_context_and_expressions() {
    assert_output(
        "
        fn reciprocal(value: f64) { 1.0 / value }
        $f = 16777216.0;
        $g = f;
        &g += 1.0;
        $wide: f64 = 16777216.0;
        wide += 1.0;
        print(f == 16777216.0f32);
        print(wide == 16777217.0f64);
        print(reciprocal(4.0));
        print(-0.0f32);
        print((0.0 / 0.0) != 0.0);
        ",
        "true\ntrue\n2.5000000000000000e-01\n-0.00000000e+00\ntrue\n",
    );
}

#[test]
fn projected_float_updates_preserve_the_numeric_type_and_sharing() {
    assert_output(
        "
        struct Samples { scale: f32, data: f64[1], precise: f128, }
        impl Samples {
            fn init() { .{scale = 1.5f32, data = [1.5f64], precise = 18446744073709551616.0f128} }
        }
        $xs = [1.5f64]; xs[0] += 0.5f64;
        print(xs[0] == 2.0f64);
        $a = Samples::init(); $b = a;
        b.data[0] /= 2.0;
        &b.scale *= 2.0;
        &a.precise += 1.0;
        print(a.data[0] == 1.5f64); print(b.data[0] == 0.75f64);
        print(a.scale == 3.0f32); print(b.precise == 18446744073709551617.0f128);
        ",
        "true\ntrue\ntrue\ntrue\ntrue\n",
    );
}

#[test]
fn binary128_keeps_precision_beyond_f64() {
    assert_output(
        "
        fn adjust(source: f128) {
            &source += 1.0;
            source
        }
        $big: f128 = 18446744073709551616.0;
        $result = adjust(big);
        print(big == 18446744073709551617.0f128);
        print(result);
        print(0.0f128 / 0.0f128);
        print(-0.0f128);
        ",
        "true\n1.84467440737095516170000000000000000e+19\nnan\n-0.00000000000000000000000000000000000e+00\n",
    );
}

#[test]
fn i128_overflow_is_checked_in_interpreter_and_native_builds() {
    let source = "
        fn double(n: i128) { n * 2 }
        print(double(170141183460469231731687303715884105727i128));
    ";
    let program = vita::redesign::check(source).unwrap();
    let (result, printed) = vita::interpreter::execute(&program, 1_000_000);
    assert!(printed.is_empty());
    let error = result.unwrap_err();
    assert!(matches!(
        error,
        vita::interpreter::RuntimeError::Failure {
            kind: vita::diagnostic::FailureKind::Overflow,
            ..
        }
    ));
    let scratch = redesign_support::Scratch::new();
    let module = scratch.0.join("overflow.ll");
    std::fs::write(&module, vita::llvm::emit(&program)).unwrap();
    for opt in ["-O0", "-O2"] {
        let executable = scratch.0.join("overflow");
        let compile = std::process::Command::new("clang")
            .arg(opt)
            .arg(&module)
            .arg("-o")
            .arg(&executable)
            .output()
            .unwrap();
        assert!(
            compile.status.success(),
            "{}",
            String::from_utf8_lossy(&compile.stderr)
        );
        let run = std::process::Command::new(executable).output().unwrap();
        assert_eq!(run.status.code(), Some(70));
        assert!(run.stdout.is_empty());
        assert_eq!(String::from_utf8(run.stderr).unwrap(), format!("{error}\n"));
    }
}
