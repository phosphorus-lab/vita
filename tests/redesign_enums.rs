mod redesign_support;

use redesign_support::{assert_error, assert_output};

#[test]
fn nominal_enum_payload_and_exhaustive_match() {
    assert_output(
        "
        enum Reading { Ready(i32), Pending, }
        fn fetch(ready: bool) -> Reading {
            ready ? { Reading::Ready(11) }! { Reading::Pending }
        }
        $value = fetch(true) => { Reading::Pending => 0, Reading::Ready(n) => n + 1, };
        print(value);
        ",
        "12\n",
    );
}

#[test]
fn result_match_can_forward_an_error() {
    assert_output(
        "
        enum Result<D, E> { Ok(D), Err(E), }
        fn twice(input: Result<i32, i32>) -> Result<i32, i32> {
            input => {
                Result::Ok(value) => Result::Ok(value * 2),
                Result::Err(error) => Result::Err(error),
            }
        }
        $reading: Result<i32, i32> = Result::Err(19);
        twice(reading) => {
            Result::Ok(value) => print(value),
            Result::Err(error) => print(error),
        };
        ",
        "19\n",
    );
}

#[test]
fn result_shorthand_constructs_and_matches_both_spellings() {
    assert_output(
        r#"
        fn read(ok: bool) -> Result<i32, str> {
            ? ok { return Ok(42); }
            Err("bad")
        }
        read(true) => { Ok(n) => print(n), Result::Err(_) => print(0) };
        read(false) => { Result::Ok(_) => print("ok"), Err(e) => print(e) };
        $pair: Result<i32, str> = Result::Ok(7);
        (pair, read(false)) => { Ok(n), Err(_) => print(n), _, _ => print(0) };
    "#,
        "42\nbad\n7\n",
    );
    assert_error("$r = Ok(1);");
    assert_error(r#"$r: Result<i32, str> = Err(42);"#);
    assert_error("enum Other { Ok(i32) } Other::Ok(1) => { Ok(n) => print(n) };");
}

#[test]
fn ordinary_callables_can_shadow_result_constructors() {
    assert_output(
        r#"
        fn Ok(n: i32) { n + 1 }
        $Err = |n: i32| n * 2;
        print(Ok(4));
        print(Err(4));
        $r: Result<i32, str> = Result::Ok(9);
        r => { Ok(n) => print(n), Err(_) => print(0) };
    "#,
        "5\n8\n9\n",
    );
}

#[test]
fn evaluates_the_matched_value_once_in_source_order() {
    assert_output(
        "
        fn source(count: i32) { &count += 1; true }
        $count = 0;
        $value = source(count) => { false => 1 / 0, true => 7, true => 1 / 0, };
        print(count);
        print(value);
        2 => { 1 => print(99), }
        2 => { _ => print(8), 2 => print(99), };
        ",
        "1\n7\n8\n",
    );
}

#[test]
fn rejects_incomplete_mistyped_and_ambiguous_matches() {
    assert_error("$value = false => { true => 1, };");
    assert_error("enum E { A, B } $value = E::A => { E::A => 1, };");
    assert_error("enum E { A, B } enum F { A, B } $value = E::A => { F::A => 1, _ => 2, };");
    assert_error("enum E { A(i32) } $value = E::A(true);");
    assert_error("enum E { A(i32) } $value = E::A;");
    assert_error("enum E { A, A } $value = E::A;");
    assert_error("$value = Result::Ok(1);");
}

#[test]
fn character_and_string_patterns_match_values() {
    assert_output(
        r#"
        $grade = 'A';
        $score = grade => { 'A' => 90, 'B' => 80, _ => 0, };
        print(score);
        "สีชมพู" => { "สีฟ้า" => print(1), "สีชมพู" => print(2), };
        $value = -0.0 => { 0.0 => 3, -0.0 => 7, _ => 0, };
        print(value);
        "#,
        "90\n2\n3\n",
    );
}

#[test]
fn payload_patterns_bind_shared_cells_and_nested_values() {
    assert_output(
        "
        struct Stats { count: i32, }
        impl Stats {
            fn init() { .{ count = 7 } }
            fn read() { .count }
        }
        enum Entry { Count(i32), Data(Stats), }
        fn first(entry: Entry) {
            entry => { Entry::Count(n) => n, Entry::Data(stats) => stats.read(), }
        }
        $value = 10;
        $entry = Entry::Count(value);
        entry => { Entry::Count(n) => { &n += 3; }, };
        print(value);
        print(first(entry));
        $result: Result<Entry, str> = Result::Ok(Entry::Data(Stats::init()));
        result => {
            Result::Ok(e) => print(first(e)),
            Result::Err(message) => print(message),
        };
        $entries: Entry[2] = [entry, Entry::Count(5)];
        print(first(entries[1]));
        ",
        "13\n13\n7\n5\n",
    );
}

#[test]
fn enum_fields_captures_and_returned_strings_keep_their_values() {
    assert_output(
        r#"
        enum Message { Reading(i32), Text(str), }
        struct Envelope { message: Message, }
        impl Envelope {
            fn init(message: Message) { .{ message = message } }
            fn open() { .message }
        }
        fn make() { Message::Text("ข้อความ") }
        $envelope = Envelope::init(make());
        $show = || envelope.open() => {
            Message::Reading(number) => print(number),
            Message::Text(text) => print(text),
        };
        show();
        "#,
        "ข้อความ\n",
    );
    assert_error("enum E { Wrap(R) } struct R { e: E, } print(1);");
    assert_error("enum E { Wrap(E) } print(1);");
}

#[test]
fn paired_result_arms_infer_success_and_error_types_independently() {
    assert_output(
        r#"
        fn parse(fail: bool) -> Result<i32, str> {
            fail ? { Result::Err("invalid") }! { Result::Ok(21) }
        }
        fn parse_label(fail: bool) {
            parse(fail) => {
                Ok(n) => Ok(n * 2i32 > 10),
                Result::Err(error) => Result::Err(error),
            }
        }
        parse_label(false) => {
            Result::Ok(label) => print(label),
            Result::Err(error) => print(error),
        };
        parse_label(true) => {
            Result::Ok(label) => print(label),
            Result::Err(error) => print(error),
        };
        "#,
        "true\ninvalid\n",
    );
}

#[test]
fn exhaustive_match_statements_can_return_from_each_arm() {
    assert_output(
        "
        enum State { A, B, }
        fn choose(state: State) -> i32 {
            state => {
                State::A => { return 20; },
                State::B => { return 22; },
            };
        }
        choose(State::A) + choose(State::B)
        ",
        "42\n",
    );
}

#[test]
fn wide_scalar_matches_keep_flat_control_flow_and_evaluate_the_scrutinee_once() {
    use std::fmt::Write;

    let mut source = "
        fn selected(count: i32) { &count += 1; 200 }
        $count = 0;
        $value = selected(count) => {
    "
    .to_owned();
    for index in 0..256 {
        if index == 200 {
            writeln!(&mut source, "{index} => 9,").unwrap();
        } else {
            writeln!(&mut source, "{index} => 1 / 0,").unwrap();
        }
    }
    source.push_str("_ => 1 / 0, }; print(value); count");
    assert_output(&source, "9\n1\n");
}

#[test]
fn unwrap_returns_the_ok_payload_and_evaluates_the_receiver_once() {
    assert_output(
        r#"
        fn parse_once(input: str, calls: i32) {
            &calls += 1;
            i32::parse(input)
        }
        $calls = 0;
        print(parse_once("95", calls).unwrap());
        print(calls);
        $n = 7;
        $result: Result<i32, bool> = Result::Ok(n);
        $value = result.unwrap();
        &value += 1;
        print(n);
        $array: Result<i32[], str> = Result::Ok([3, 4]);
        print(array.unwrap()[1]);
        $inner: Result<str, bool> = Result::Ok("hello");
        $outer: Result<Result<str, bool>, i32> = Result::Ok(inner);
        print(outer.unwrap().unwrap());
        "#,
        "95\n1\n8\n4\nhello\n",
    );
    assert_error(r#"i32::parse("7").unwrap(0)"#);
    assert_error(r#"enum Other { Ok(i32), Err(str) } Other::Ok(3).unwrap()"#);
}
