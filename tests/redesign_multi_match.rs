mod redesign_support;

use redesign_support::{assert_error, assert_output};

#[test]
fn subjects_are_evaluated_once_in_order_and_the_first_arm_wins() {
    assert_output(
        "
        fn next(count: i32) { &count += 1; count }
        $count = 0;
        $value = (next(count), next(count)) => {
            1 | 3, 2 => 19,
            1, 2 => 1 / 0,
            _, _ => 0,
        };
        print(count);
        print(value);
        3 => { 1 | 2 => print(99), 3 | 4 => print(7), };
        (1, 2) => { 3, _ => print(99), };
        ",
        "2\n19\n7\n",
    );
}

#[test]
fn finite_cartesian_coverage_and_enum_bindings() {
    assert_output(
        "
        enum Entry { Count(i32), Total(i32), Empty, }
        fn combine(entry: Entry, ready: bool) -> i32 {
            (entry, ready) => {
                Entry::Count(n) | Entry::Total(n), true => { &n += 2; n },
                Entry::Count(n) | Entry::Total(n), false => n,
                Entry::Empty, false | true => 0,
            }
        }
        $n = 7;
        print(combine(Entry::Count(n), true));
        print(n);
        print(combine(Entry::Total(2), false));
        print(combine(Entry::Empty, true));
        print((false, true) => {
            true, _ => 1,
            false, false | true => 2,
        });
        print(false => { true | false => 3, });
        ",
        "9\n9\n2\n0\n2\n3\n",
    );
}

#[test]
fn multiple_payload_columns_and_loop_control() {
    assert_output(
        "
        enum Entry { Data(i32), Empty, }
        fn calculate(left: Entry, right: Entry) {
            (left, right) => {
                Entry::Data(a), Entry::Data(b) => a + b,
                _, _ => 0,
            }
        }
        print(calculate(Entry::Data(8), Entry::Data(7)));
        * {
            (true, false) => {
                true, true => { continue; },
                true, false => { break; },
                false, _ => print(99),
            };
        }
        print(1);
        ",
        "15\n1\n",
    );
}

#[test]
fn a_match_can_be_the_unit_tail_of_a_function() {
    assert_output(
        "
        fn one(n: i32) { n => { 1 | 2 => { print(n); }, } }
        fn two(a: i32, b: i32) { (a, b) => { 1, 2 => { print(a + b); }, } }
        one(1);
        one(0);
        two(1, 2);
        two(2, 1);
        ",
        "1\n3\n",
    );
}

#[test]
fn returning_from_a_subject_preserves_earlier_effects_and_skips_later_subjects() {
    assert_output(
        "
        fn answer() -> i32 {
            ({ print(1); true }, { print(2); return 42; }, { print(3); true }) => {
                _, _, _ => 0,
            }
        }
        print(answer());
        ",
        "1\n2\n42\n",
    );
}

#[test]
fn wide_enum_columns_can_be_exhaustive() {
    use std::fmt::Write;

    let mut source = String::from("enum Entry {");
    for value in 0..64 {
        write!(source, "V{value},").unwrap();
    }
    source.push_str("} print((Entry::V63, true) => {");
    for value in 0..64 {
        write!(source, "Entry::V{value}, _ => {value}i32,").unwrap();
    }
    source.push_str("});");
    assert_output(&source, "63\n");
}

#[test]
fn rejects_wrong_arity_incomplete_coverage_and_inconsistent_bindings() {
    assert_error("$value = (true, false) => { _ => 1, };");
    assert_error("$value = true => { _, _ => 1, };");
    assert_error("$value = (true, false) => { true, _ => 1, _, false => 2, };");
    assert_error("$value = false => { true | true => 1, };");
    assert_error("enum E { A(i32), B(i32) } $value = E::A(1) => { E::A(a) | E::B(b) => 0, };");
    assert_error("enum E { A(i32), B(bool) } $value = E::A(1) => { E::A(a) | E::B(a) => 0, };");
}
