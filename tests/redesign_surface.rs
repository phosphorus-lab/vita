mod redesign_support;
use redesign_support::{Scratch, assert_error, assert_output, assert_program};

#[test]
fn closure_captures_current_cell() {
    assert_output(
        "$step = 2; $advance = |$i32 n| n + step; $saved = step; step = 10; &saved += 1; advance(5)",
        "8\n",
    );
    assert_output("$double = |$i32 x| x * 2; $also = double; also(5)", "10\n");
}

#[test]
fn generic_calls_share_and_specialize_by_argument() {
    assert_output(
        "fn Inc<T>($T n) { n += 1; n } $i64 a = 2; $b = Inc(&a); print(a); print(b); Inc(10)",
        "3\n3\n11\n",
    );
}

#[test]
fn io_write_and_writeln_format_scalars_and_preserve_line_boundaries() {
    assert_output(
        r#"
        #stdlib::io;
        io::write("เริ่ม\0"); io::write('🌱'); io::write(true); io::write(-3);
        io::write(18446744073709551615u64); io::writeln();
        io::write(-170141183460469231731687303715884105728i128); io::writeln("!");
        io::write(1.5f32); io::write('|'); io::write(2.5f64); io::writeln();
        io::write(0.0f128 / 0.0f128); io::write(1.0f128); io::writeln(false);
        io::writeln('จ'); io::write("end");
        "#,
        "เริ่ม\0🌱true-318446744073709551615\n-170141183460469231731687303715884105728!\n1.50000000e+00|2.5000000000000000e+00\nnan1.00000000000000000000000000000000000e+00false\nจ\nend",
    );
    assert_error("io::writeln(5);");
    assert_error("#stdlib::io; io::write();");
    assert_error("#stdlib::io; io::writeln(1, 2);");
}

#[test]
fn builtin_io_requires_import_for_qualified_call() {
    assert_output("#stdlib::io; io::print(7);", "7\n");
    assert_error("io::print(7);");
}

#[test]
fn grouped_file_imports_respect_visibility() {
    let dir = Scratch::new();
    let net = dir.0.join("network");
    std::fs::create_dir(&net).unwrap();
    std::fs::write(
        net.join("http.vita"),
        "fn private($i32 n) { n + 1 } @fn port() { private(79) }",
    )
    .unwrap();
    std::fs::write(net.join("https.vita"), "@fn port() { 443 }").unwrap();
    let entry = dir.0.join("main.vita");
    let mode = vita::driver::Frontend::Redesign;
    let check = || vita::driver::execute(&["check".into(), entry.display().to_string()], mode);
    std::fs::write(
        &entry,
        "#network::{http, https}; http::port() + https::port()",
    )
    .unwrap();
    check().unwrap();
    assert_program(&vita::compile_redesign_file(&entry).unwrap(), "523\n");
    std::fs::write(&entry, "#network::http; http::private(3)").unwrap();
    assert!(check().unwrap_err().1.contains("no public function"));
    std::fs::write(net.join("http.vita"), "#http; @fn port() { 0 }").unwrap();
    assert!(check().unwrap_err().1.contains("cyclic import"));
}

#[test]
fn closure_escapes_its_defining_function() {
    assert_output(
        "fn adder($i32 step) { |$i32 x| step + x } fn apply($f, $i32 x) { f(x) } $plus = adder(3); apply(plus, 7)",
        "10\n",
    );
}

#[test]
fn generic_enums_distinguish_closure_environment_types() {
    assert_output(
        r#"
        fn make($value) { || value }
        fn wrap<T>($T value) -> Result<T, str> { Result::Ok(value) }
        $one = wrap(make(5));
        $two = wrap(make("hello"));
        one => { Result::Ok($cb) => print(cb()), Result::Err($msg) => print(msg) };
        two => { Result::Ok($cb) => print(cb()), Result::Err($msg) => print(msg) };
        "#,
        "5\nhello\n",
    );
}

#[test]
fn ordinary_writes_detach_the_closure_environment() {
    assert_output(
        "$seed = 1; $next = || { seed += 1; seed }; $other = next; print(next()); print(other()); print(next()); seed",
        "2\n2\n3\n1\n",
    );
}

#[test]
fn nested_array_and_record_elements_share_only_the_selected_paths() {
    assert_output(
        r#"
        struct Reading { $i32 value, }
        impl Reading { fn init($i32 n) { .{ value = n, } } }
        $a = [[Reading::init(3), Reading::init(4)], [Reading::init(5), Reading::init(6)]];
        $b = a;
        $saved = a[0];
        b[0][1].value += 10;
        &saved[0].value += 20;
        print(a[0][0].value); print(b[0][0].value);
        print(a[0][1].value); b[0][1].value
    "#,
        "23\n23\n4\n14\n",
    );
}

#[test]
fn imported_instances_enforce_method_visibility() {
    let dir = Scratch::new();
    std::fs::write(
        dir.0.join("readings.vita"),
        r#"
        struct Reading { $i32 value, }
        impl Reading {
            fn hidden() { .value }
            @fn get() { .hidden() }
            fn init() { .{ value = 9, } }
        }
        @fn make() { Reading::init() }
    "#,
    )
    .unwrap();
    let entry = dir.0.join("main.vita");
    std::fs::write(&entry, "#readings; $r = readings::make(); r.get()").unwrap();
    assert_program(&vita::compile_redesign_file(&entry).unwrap(), "9\n");
    std::fs::write(&entry, "#readings; $r = readings::make(); r.hidden()").unwrap();
    assert!(
        vita::compile_redesign_file(&entry)
            .unwrap_err()
            .message
            .contains("private")
    );
}

#[test]
fn readings_example_conforms_on_both_backends() {
    assert_output(
        include_str!("../examples/redesign/readings.vita"),
        "20\n25\n65\n",
    );
}

#[test]
fn closure_captures_a_method_receiver() {
    assert_output(
        r#"
        struct Sample { $value, }
        impl Sample {
            fn init() { .{ value = 3, } }
            fn reader() { || .value }
        }
        $s = Sample::init(); $read = s.reader(); &s.value += 2;
        s.value += 10; print(read()); s.value
    "#,
        "5\n15\n",
    );
}
