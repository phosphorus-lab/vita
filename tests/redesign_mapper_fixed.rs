mod redesign_support;

use redesign_support::assert_output;

#[test]
fn mappers_can_share_writes_with_earlier_fixed_parameters() {
    assert_output(
        "
        fn sum(base: i32, items: i32... => {
            Integer(n) => { &base += n; base + 0 },
        }) {
            base + items[0] + items[1]
        }
        $base = 10;
        print(sum(base, 1, 2));
        print(base);
        ",
        "37\n13\n",
    );
}

#[test]
fn ordinary_rebinding_of_a_fixed_parameter_has_a_diagnostic() {
    for source in [
        "
        fn sum(base: i32, items: i32... => {
            Integer(n) => { base = n; base },
        }) { base }
        print(sum(1, 2));
        ",
        "
        fn sum(base: i32[1], items: i32... => {
            Integer(n) => { base[0] += n; base[0] },
        }) { base[0] }
        print(sum([1], 2));
        ",
        "
        fn sum(base: i32, items: i32... => {
            Integer(n) => { base = n; base },
        }) {}
        fn caller() { sum(1, 2, { return; }); }
        caller();
        ",
    ] {
        let Err(error) = vita::redesign::check(source) else {
            panic!("ordinary write to a fixed parameter was accepted: {source}");
        };
        assert!(
            error
                .message
                .contains("ordinary writes to fixed parameters"),
            "{error}"
        );
    }
}
