mod redesign_support;

use redesign_support::assert_output;

#[test]
fn mappers_can_share_writes_with_earlier_fixed_parameters() {
    assert_output(
        "
        fn sum(base: i32, items: i32... => {
            Integer(n) => { &base += n; base + 0 },
        }) { base + items[0] + items[1] }
        $base = 10;
        print(sum(base, 1, 2));
        print(base);
        ",
        "37\n13\n",
    );
}

#[test]
fn fixed_parameters_rebind_before_later_mappers_and_the_body() {
    assert_output(
        "
        fn sum(base: i32, data: i32[1], items: i32... => {
            Integer(n) => { base += n; data[0] += base; data[0] + 0 },
        }) {
            print(base);
            print(data[0]);
            items[0] + items[1]
        }
        $base = 10;
        $data = [100];
        print(sum(base, data, 1, 2));
        print(base);
        print(data[0]);
        ",
        "13\n124\n235\n10\n100\n",
    );
}

#[test]
fn a_fixed_parameters_grant_survives_updates_and_clears_on_rebinding() {
    assert_output(
        "
        fn leave(base: i32, items: i32... => {
            Integer(n) => {
                ? n == 1 { base += 1; }! { base = base + n; }
                base
            },
            Boolean(stop) => { base += 100; return base; },
        }) -> i32 { base }
        $shared = 10;
        print(leave(&shared, 1, true));
        print(shared);
        $detached = 20;
        print(leave(&detached, 1, 2, true));
        print(detached);
        ",
        "111\n111\n123\n21\n",
    );
}

#[test]
fn a_fixed_parameter_with_dynamic_shape_can_be_rebound_to_a_new_length() {
    assert_output(
        "
        fn change(data: i32[], items: i32... => {
            Integer(n) => { data = [n, n + 1]; n },
        }) { data[1] }
        $data = [10];
        print(change(data, 20));
        print(data[0]);
        ",
        "21\n10\n",
    );
}

#[test]
fn a_read_only_mapper_uses_the_unwrapped_element_payload() {
    let source = r#"
        fn labels(prefix: str, items: str... => {
            Integer(n) => str::format("{}{}", prefix, n),
        }) { items[0] }
        print(labels("n=", 5));
    "#;
    let program = vita::redesign::check(source).unwrap();
    let mapper = program
        .functions
        .iter()
        .find(|f| f.name.contains("#mapper."))
        .unwrap();
    let vita::ir::Type::CellEnum { variants, .. } = &mapper.result else {
        panic!("mapper must return an outcome");
    };
    assert_eq!(
        variants[0].1,
        Some(vita::ir::Type::Cell(vita::ir::Scalar::Str))
    );
    redesign_support::assert_program(&program, "n=5\n");
}

#[test]
fn only_the_mapper_that_rebinds_a_fixed_parameter_forwards_it() {
    assert_output(
        "
        struct Counter { value: i32 }
        impl Counter {
            fn reset(value: i32) { .value = value; }
        }
        fn change(counter: Counter, items: i32... => {
            Boolean(flag) => 0,
            Integer(n) => { counter.reset(n); n },
        }) { counter.value }
        $counter: Counter = .{ value = 10 };
        print(change(counter, true, 20));
        print(counter.value);
        ",
        "20\n10\n",
    );
}
