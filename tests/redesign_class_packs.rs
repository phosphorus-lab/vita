mod redesign_support;

use redesign_support::{assert_error, assert_output};

#[test]
fn inherited_class_mapping_keeps_original_prefix_names() {
    assert_output(
        r#"
        class Measure {
            fn measure(left: i32, right: i32, items: i32... => {
                Integer(value) => { $base = left * 10 + right; base + value },
                Boolean(value) => { return left * 10 + right; },
            }) -> i32;
        }
        struct Reading { n: i32 }
        impl Reading: Measure {
            fn measure(right, left, numbers) { numbers[0] + .n }
        }
        $r: Reading = .{ n = 1 };
        print(r.measure(2, 3, 4));
        print(r.measure(2, 3, true, { print(99); 4 }));
        "#,
        "28\n23\n",
    );
}

#[test]
fn typed_impl_pack_inherits_or_overrides_the_class_mapping() {
    assert_output(
        r#"
        class Measure {
            fn measure(base: i32, items: i32... => {
                Integer(n) => base + n,
            }) -> i32;
        }
        struct Inherited { offset: i32 }
        struct Override { offset: i32 }
        impl Inherited: Measure {
            fn measure(seed: i32, values: i32...) { values[0] + .offset }
        }
        impl Override: Measure {
            fn measure(seed: i32, values: i32... => {
                Integer(n) => seed * n,
            }) { values[0] + .offset }
        }
        $a: Inherited = .{ offset = 1 };
        $b: Override = .{ offset = 1 };
        print(a.measure(3, 4));
        print(b.measure(3, 4));
        "#,
        "8\n13\n",
    );
}

#[test]
fn explicitly_typed_impl_pack_must_match_class_variadicity() {
    assert_error(
        "
        class Measure { fn measure(items: i32...) -> i32; }
        struct R { value: i32 }
        impl R: Measure { fn measure(items: i32) { items + .value } }
        ",
    );
    assert_error(
        "
        class Measure { fn measure(value: i32) -> i32; }
        struct R { value: i32 }
        impl R: Measure { fn measure(values: i32...) { values[0] + .value } }
        ",
    );
}

#[test]
fn inherited_mapping_can_use_renamed_prefix_before_a_caller_return() {
    assert_output(
        r#"
        class Adjust {
            fn adjust(base: i32, items: i32... => {
                Integer(n) => { &base += n; n },
            });
        }
        struct Counter { offset: i32 }
        impl Counter: Adjust {
            fn adjust(seed, values) { print(.offset + values[0] + seed); }
        }
        fn run(counter: Counter, base: i32) -> i32 {
            counter.adjust(&base, 2, { return base; });
        }
        $counter: Counter = .{ offset = 1 };
        $start = 7;
        print(run(counter, &start));
        print(start);
        "#,
        "9\n9\n",
    );
}
